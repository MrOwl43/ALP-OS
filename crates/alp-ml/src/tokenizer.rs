// SPDX-License-Identifier: AGPL-3.0-or-later
//! The text side's tokenizer: the BPE model in a Hugging Face
//! `tokenizer.json` (Gemma's, for SigLIP2), with byte fallback.
//!
//! Only the parts SigLIP2's file uses are read. Anything else in the file
//! (another model type, an unknown normaliser or pre-tokeniser) is refused
//! when the file is loaded, so a wrong file fails loudly instead of giving
//! quietly wrong numbers.
//!
//! The file is checked against its pinned size and SHA-256 before this code
//! sees it (see `models`).

use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

/// How a text becomes a fixed-length row of ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextShape {
    /// Ids per text; shorter texts are padded, longer ones cut.
    pub length: usize,
    /// Added at the end, inside `length` (Gemma's `<eos>`), if any.
    pub eos: Option<u32>,
    /// Fills the rest of the row (Gemma's `<pad>`).
    pub pad: u32,
    /// Lower-case the text first (SigLIP was trained on lower-case text).
    pub lowercase: bool,
}

/// SigLIP2's text shape: 64 ids, `<eos>` = 1, `<pad>` = 0, lower case.
/// VERIFY against the reference tokenizer (the test task, step 2).
pub const SIGLIP2: TextShape = TextShape {
    length: 64,
    eos: Some(1),
    pad: 0,
    lowercase: true,
};

/// Longest text accepted, in bytes, before it is cut to `length` ids.
pub const MAX_TEXT_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenizerError(pub String);

impl std::fmt::Display for TokenizerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TokenizerError {}

fn bad(s: impl Into<String>) -> TokenizerError {
    TokenizerError(s.into())
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Merge {
    Text(String),
    Pair(String, String),
}

#[derive(Deserialize)]
struct BpeFile {
    #[serde(rename = "type")]
    kind: String,
    vocab: HashMap<String, u32>,
    merges: Vec<Merge>,
    #[serde(default)]
    unk_token: Option<String>,
    #[serde(default)]
    byte_fallback: bool,
    #[serde(default)]
    ignore_merges: bool,
    #[serde(default)]
    continuing_subword_prefix: Option<String>,
    #[serde(default)]
    end_of_word_suffix: Option<String>,
    #[serde(default)]
    fuse_unk: bool,
}

#[derive(Deserialize)]
struct TokenizerFile {
    #[serde(default)]
    normalizer: Value,
    #[serde(default)]
    pre_tokenizer: Value,
    model: BpeFile,
}

/// A normalising step the file asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Norm {
    Replace(String, String),
    Prepend(String),
    Lowercase,
}

/// How the text is split into words before BPE.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Split {
    /// The whole text is one word.
    None,
    /// Split on a literal string, keeping it on the word before it
    /// (`merged_with_previous`), the word after it (`merged_with_next`),
    /// as a word of its own (`isolated`) or dropping it (`removed`).
    Literal(String, Behaviour),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Behaviour {
    Removed,
    Isolated,
    MergedWithPrevious,
    MergedWithNext,
}

/// A loaded tokenizer.
pub struct Tokenizer {
    vocab: HashMap<String, u32>,
    /// (left id, right id) -> (rank, merged id)
    merges: HashMap<(u32, u32), (u32, u32)>,
    unk: Option<u32>,
    byte_fallback: bool,
    ignore_merges: bool,
    fuse_unk: bool,
    norms: Vec<Norm>,
    split: Split,
    /// Ids of `<0x00>` .. `<0xFF>`, when the vocabulary has them.
    bytes: Vec<Option<u32>>,
}

fn norms_from(v: &Value, out: &mut Vec<Norm>) -> Result<(), TokenizerError> {
    if v.is_null() {
        return Ok(());
    }
    let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "Sequence" => {
            for n in v
                .get("normalizers")
                .and_then(Value::as_array)
                .ok_or_else(|| bad("normalizer Sequence without normalizers"))?
            {
                norms_from(n, out)?;
            }
        }
        "Replace" => {
            let pat = v
                .get("pattern")
                .and_then(|p| p.get("String"))
                .and_then(Value::as_str)
                .ok_or_else(|| bad("only literal Replace patterns are supported"))?;
            let with = v
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("Replace without content"))?;
            out.push(Norm::Replace(pat.to_string(), with.to_string()));
        }
        "Prepend" => {
            let p = v
                .get("prepend")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("Prepend without text"))?;
            out.push(Norm::Prepend(p.to_string()));
        }
        "Lowercase" => out.push(Norm::Lowercase),
        other => return Err(bad(format!("normalizer {other:?} is not supported"))),
    }
    Ok(())
}

fn split_from(v: &Value) -> Result<Split, TokenizerError> {
    if v.is_null() {
        return Ok(Split::None);
    }
    let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "Split" => {
            let pat = v
                .get("pattern")
                .and_then(|p| p.get("String"))
                .and_then(Value::as_str)
                .ok_or_else(|| bad("only literal Split patterns are supported"))?;
            if v.get("invert").and_then(Value::as_bool).unwrap_or(false) {
                return Err(bad("inverted Split is not supported"));
            }
            let b = match v.get("behavior").and_then(Value::as_str).unwrap_or("") {
                "Removed" => Behaviour::Removed,
                "Isolated" => Behaviour::Isolated,
                "MergedWithPrevious" => Behaviour::MergedWithPrevious,
                "MergedWithNext" => Behaviour::MergedWithNext,
                other => return Err(bad(format!("Split behavior {other:?} is not supported"))),
            };
            if pat.is_empty() {
                return Err(bad("empty Split pattern"));
            }
            Ok(Split::Literal(pat.to_string(), b))
        }
        other => Err(bad(format!("pre_tokenizer {other:?} is not supported"))),
    }
}

impl Tokenizer {
    /// Reads a `tokenizer.json`.
    pub fn from_json(bytes: &[u8]) -> Result<Self, TokenizerError> {
        let file: TokenizerFile =
            serde_json::from_slice(bytes).map_err(|e| bad(format!("tokenizer.json: {e}")))?;
        let m = file.model;
        if m.kind != "BPE" {
            return Err(bad(format!("model type {:?} is not supported", m.kind)));
        }
        if m.continuing_subword_prefix
            .as_deref()
            .is_some_and(|s| !s.is_empty())
            || m.end_of_word_suffix
                .as_deref()
                .is_some_and(|s| !s.is_empty())
        {
            return Err(bad("subword prefixes and suffixes are not supported"));
        }
        let mut merges = HashMap::with_capacity(m.merges.len());
        for (rank, merge) in m.merges.iter().enumerate() {
            let (l, r) = match merge {
                Merge::Pair(l, r) => (l.as_str(), r.as_str()),
                Merge::Text(t) => t
                    .split_once(' ')
                    .ok_or_else(|| bad(format!("merge {t:?} has no space")))?,
            };
            let (Some(&li), Some(&ri)) = (m.vocab.get(l), m.vocab.get(r)) else {
                return Err(bad(format!("merge {l:?} {r:?} uses an unknown token")));
            };
            let joined = format!("{l}{r}");
            let Some(&ji) = m.vocab.get(&joined) else {
                return Err(bad(format!(
                    "merge result {joined:?} is not in the vocabulary"
                )));
            };
            let rank = u32::try_from(rank).map_err(|_| bad("too many merges"))?;
            // The first listing of a pair wins, as in the reference.
            merges.entry((li, ri)).or_insert((rank, ji));
        }
        let unk = match &m.unk_token {
            Some(u) => Some(
                *m.vocab
                    .get(u)
                    .ok_or_else(|| bad(format!("unk_token {u:?} is not in the vocabulary")))?,
            ),
            None => None,
        };
        let bytes = (0..=255u8)
            .map(|b| m.vocab.get(&format!("<0x{b:02X}>")).copied())
            .collect::<Vec<_>>();
        let mut norms = Vec::new();
        norms_from(&file.normalizer, &mut norms)?;
        Ok(Self {
            vocab: m.vocab,
            merges,
            unk,
            byte_fallback: m.byte_fallback,
            ignore_merges: m.ignore_merges,
            fuse_unk: m.fuse_unk,
            norms,
            split: split_from(&file.pre_tokenizer)?,
            bytes,
        })
    }

    /// Number of tokens in the vocabulary.
    #[must_use]
    pub fn vocab_size(&self) -> usize {
        self.vocab.len()
    }

    fn normalise(&self, text: &str) -> String {
        let mut s = text.to_string();
        for n in &self.norms {
            match n {
                Norm::Replace(a, b) => s = s.replace(a.as_str(), b),
                Norm::Prepend(p) => {
                    if !s.is_empty() {
                        s = format!("{p}{s}");
                    }
                }
                Norm::Lowercase => s = s.to_lowercase(),
            }
        }
        s
    }

    fn words<'a>(&self, s: &'a str) -> Vec<&'a str> {
        let Split::Literal(pat, how) = &self.split else {
            return if s.is_empty() { vec![] } else { vec![s] };
        };
        let mut out = Vec::new();
        let mut start = 0;
        let mut pending_next: Option<usize> = None;
        for (i, _) in s.match_indices(pat.as_str()) {
            let end = i + pat.len();
            match how {
                Behaviour::Removed => {
                    out.push(&s[start..i]);
                    start = end;
                }
                Behaviour::Isolated => {
                    out.push(&s[start..i]);
                    out.push(&s[i..end]);
                    start = end;
                }
                Behaviour::MergedWithPrevious => {
                    out.push(&s[start..end]);
                    start = end;
                }
                Behaviour::MergedWithNext => {
                    out.push(&s[pending_next.unwrap_or(start)..i]);
                    pending_next = Some(i);
                    start = end;
                }
            }
        }
        let tail_from = match how {
            Behaviour::MergedWithNext => pending_next.unwrap_or(start),
            _ => start,
        };
        out.push(&s[tail_from..]);
        out.retain(|w| !w.is_empty());
        out
    }

    fn bpe_word(&self, word: &str, out: &mut Vec<u32>) {
        if self.ignore_merges
            && let Some(&id) = self.vocab.get(word)
        {
            out.push(id);
            return;
        }
        // Start from single characters (or their bytes).
        let mut syms: Vec<u32> = Vec::with_capacity(word.len());
        let mut buf = [0u8; 4];
        for c in word.chars() {
            let cs = c.encode_utf8(&mut buf);
            if let Some(&id) = self.vocab.get(&*cs) {
                syms.push(id);
            } else if self.byte_fallback && cs.bytes().all(|b| self.bytes[usize::from(b)].is_some())
            {
                for b in cs.bytes() {
                    // Every byte of this character has a token.
                    syms.extend(self.bytes[usize::from(b)]);
                }
            } else if let Some(u) = self.unk
                && !(self.fuse_unk && syms.last() == Some(&u))
            {
                syms.push(u);
            }
        }
        // Merge the best-ranked pair until none is left.
        loop {
            let mut best: Option<(usize, u32, u32)> = None;
            for i in 0..syms.len().saturating_sub(1) {
                if let Some(&(rank, id)) = self.merges.get(&(syms[i], syms[i + 1]))
                    && best.is_none_or(|(_, r, _)| rank < r)
                {
                    best = Some((i, rank, id));
                }
            }
            let Some((i, _, id)) = best else { break };
            syms[i] = id;
            syms.remove(i + 1);
        }
        out.extend(syms);
    }

    /// Ids for `text`, before cutting and padding.
    #[must_use]
    pub fn ids(&self, text: &str) -> Vec<u32> {
        let s = self.normalise(text);
        let mut out = Vec::new();
        for w in self.words(&s) {
            self.bpe_word(w, &mut out);
        }
        out
    }

    /// The fixed-length row the text model takes.
    #[must_use]
    pub fn encode(&self, text: &str, shape: &TextShape) -> Vec<i64> {
        let mut text = clean(text, shape.lowercase);
        if text.len() > MAX_TEXT_BYTES {
            let mut cut = MAX_TEXT_BYTES;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
        }
        let mut ids = self.ids(&text);
        let room = shape
            .length
            .saturating_sub(usize::from(shape.eos.is_some()));
        ids.truncate(room);
        ids.extend(shape.eos);
        ids.resize(shape.length, shape.pad);
        ids.into_iter().map(i64::from).collect()
    }
}

/// Collapses runs of white space to one space, trims, drops control
/// characters and, if asked, lower-cases.
#[must_use]
pub fn clean(text: &str, lowercase: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if c.is_control() {
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    if lowercase { out.to_lowercase() } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny Gemma-like file: "▁" for spaces, byte fallback, two merges.
    fn tiny() -> Tokenizer {
        let mut vocab = serde_json::Map::new();
        let mut put = |t: &str, id: u32| {
            vocab.insert(t.to_string(), Value::from(id));
        };
        put("<pad>", 0);
        put("<eos>", 1);
        put("<bos>", 2);
        put("<unk>", 3);
        for b in 0..=255u32 {
            put(&format!("<0x{b:02X}>"), 4 + b);
        }
        let base = 260;
        for (i, t) in [
            "▁", "d", "o", "g", "c", "a", "t", "▁d", "og", "▁dog", "μ", "ν", "β", "μν",
        ]
        .iter()
        .enumerate()
        {
            put(t, base + i as u32);
        }
        let file = serde_json::json!({
            "normalizer": {"type": "Replace", "pattern": {"String": " "}, "content": "▁"},
            "pre_tokenizer": null,
            "model": {
                "type": "BPE", "vocab": vocab, "unk_token": "<unk>", "byte_fallback": true,
                "ignore_merges": false, "fuse_unk": true,
                "merges": ["o g", ["▁", "d"], "▁d og", "μ ν"]
            }
        });
        Tokenizer::from_json(file.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn merges_follow_their_rank() {
        let t = tiny();
        // "▁dog": "og" (rank 0) first, then "▁d" (rank 1), then "▁d og".
        assert_eq!(t.ids(" dog"), vec![269]);
        assert_eq!(t.ids("dog"), vec![261, 268]);
        assert_eq!(t.ids("cat"), vec![264, 265, 266]);
    }

    #[test]
    fn unknown_letters_fall_back_to_bytes() {
        let t = tiny();
        // "é" is not in the vocabulary: its two UTF-8 bytes.
        assert_eq!(t.ids("é"), vec![4 + 0xC3, 4 + 0xA9]);
        // Right-to-left text in the vocabulary merges like anything else.
        assert_eq!(t.ids("μνβ"), vec![273, 272]);
    }

    #[test]
    fn missing_byte_tokens_fall_back_to_unk() {
        let mut vocab = serde_json::Map::new();
        vocab.insert("<unk>".into(), Value::from(256));
        for b in 0..=255u32 {
            if b != 0xC3 {
                vocab.insert(format!("<0x{b:02X}>"), Value::from(b));
            }
        }
        let file = serde_json::json!({
            "model": {"type": "BPE", "vocab": vocab, "merges": [], "unk_token": "<unk>",
                      "byte_fallback": true, "fuse_unk": true}
        });
        let t = Tokenizer::from_json(file.to_string().as_bytes()).unwrap();
        assert_eq!(t.ids("é"), vec![256]);
        assert_eq!(t.ids("éé"), vec![256]);
        assert_eq!(t.ids("€"), vec![0xE2, 0x82, 0xAC]);
    }

    #[test]
    fn encode_cuts_ends_and_pads() {
        let t = tiny();
        let shape = TextShape {
            length: 5,
            eos: Some(1),
            pad: 0,
            lowercase: true,
        };
        assert_eq!(t.encode("  DOG ", &shape), vec![261, 268, 1, 0, 0]);
        let long = t.encode("cat cat cat", &shape);
        assert_eq!(long.len(), 5);
        assert_eq!(long[4], 1, "eos stays inside the row");
        let no_eos = TextShape { eos: None, ..shape };
        assert_eq!(t.encode("dog", &no_eos), vec![261, 268, 0, 0, 0]);
    }

    #[test]
    fn clean_collapses_space_and_drops_controls() {
        assert_eq!(clean("  A\t\nb\u{0}  c ", true), "a b c");
        assert_eq!(clean("μνβ  θζξ", true), "μνβ θζξ");
        assert_eq!(clean("", true), "");
    }

    #[test]
    fn unsupported_files_are_refused() {
        let wp = serde_json::json!({"model": {"type": "WordPiece", "vocab": {}, "merges": []}});
        assert!(Tokenizer::from_json(wp.to_string().as_bytes()).is_err());
        let norm = serde_json::json!({
            "normalizer": {"type": "NFKC"},
            "model": {"type": "BPE", "vocab": {}, "merges": []}
        });
        let e = Tokenizer::from_json(norm.to_string().as_bytes())
            .err()
            .unwrap();
        assert!(e.0.contains("NFKC"), "{e}");
        assert!(Tokenizer::from_json(b"not json").is_err());
    }

    #[test]
    fn literal_splits_keep_the_space_where_asked() {
        let file = |b: &str| {
            serde_json::json!({
                "pre_tokenizer": {"type": "Split", "pattern": {"String": " "}, "behavior": b, "invert": false},
                "model": {"type": "BPE", "vocab": {"a": 0, "b": 1, " ": 2}, "merges": []}
            })
            .to_string()
        };
        let t = Tokenizer::from_json(file("MergedWithPrevious").as_bytes()).unwrap();
        assert_eq!(t.words("a b"), vec!["a ", "b"]);
        let t = Tokenizer::from_json(file("MergedWithNext").as_bytes()).unwrap();
        assert_eq!(t.words("a b"), vec!["a", " b"]);
        let t = Tokenizer::from_json(file("Isolated").as_bytes()).unwrap();
        assert_eq!(t.words("a b"), vec!["a", " ", "b"]);
        let t = Tokenizer::from_json(file("Removed").as_bytes()).unwrap();
        assert_eq!(t.words("a  b"), vec!["a", "b"]);
    }
}
