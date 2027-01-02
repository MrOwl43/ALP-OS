// SPDX-License-Identifier: AGPL-3.0-or-later
//! Import from a phone by cable (demo 0.70): which phones are plugged in, what
//! the person does on the phone first, and whose phone it is. Pure model, no
//! GTK.

use serde_json::Value;

use crate::i18n::Texts;
use crate::set::Media;

/// alpd's key for "nothing to see yet": the page asks again by itself.
pub const WAITS: &str = "import.phone_waits";
/// alpd's key for a phone or disk that was pulled out.
pub const UNPLUGGED: &str = "import.unplugged";

/// A phone that is plugged in (`state.cable`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phone {
    pub id: String,
    /// What it calls itself; an iPhone only says that it is one.
    pub name: String,
    pub apple: bool,
    /// Under which name its photos went last time.
    pub whose: Option<String>,
}

pub fn phones(state: &Value) -> Vec<Phone> {
    let word = |v: &Value| v.as_str().filter(|w| !w.is_empty()).map(str::to_string);
    (state["cable"].as_array().into_iter().flatten())
        .filter_map(|p| {
            Some(Phone {
                id: word(&p["id"])?,
                name: word(&p["name"]).unwrap_or_default(),
                apple: p["kind"] == "iphone",
                whose: word(&p["whose"]),
            })
        })
        .collect()
}

/// The kind of [`Media`] a phone is for the lists of disks.
pub const KIND: &str = "phone";

impl Phone {
    /// As the lists of disks have it.
    pub fn media(&self, t: &Texts) -> Media {
        Media {
            id: self.id.clone(),
            label: Some(self.called(t)),
            fs_type: None,
            size_bytes: None,
            kind: Some(KIND.into()),
            refused: None,
        }
    }

    fn called(&self, t: &Texts) -> String {
        match self.name.as_str() {
            "" => t.t("import3.phone"),
            n => n.to_string(),
        }
    }

    /// The name its photos go under when nobody chose another.
    pub fn first_name(&self, t: &Texts) -> String {
        self.whose.clone().unwrap_or_else(|| self.called(t))
    }

    /// What can be chosen: `chosen` and its own name first, then the phones
    /// Files knows already.
    pub fn names(&self, t: &Texts, chosen: &str, known: &[String]) -> Vec<String> {
        let mut v = vec![self.called(t)];
        let more = self.whose.iter().chain(known).map(String::as_str);
        for n in more.chain([chosen]) {
            if !v.iter().any(|x| x == n) {
                v.push(n.to_string());
            }
        }
        v
    }

    /// What the chooser means, behind its "?".
    pub fn help(&self, t: &Texts) -> String {
        let mut w = t.t("import3.whose.help");
        if self.apple {
            w += " ";
            w += &t.t("import3.whose.icloud");
        }
        w
    }

    /// What the person does on the phone first: the title, and each step with
    /// the word that stands on the phone.
    pub fn allow(&self) -> (&'static str, [(&'static str, Option<&'static str>); 3]) {
        if self.apple {
            (
                "import3.allow.iphone",
                [
                    ("import3.allow.iphone.1", None),
                    ("import3.allow.iphone.2", Some("import3.allow.iphone.2.b")),
                    ("import3.allow.iphone.3", None),
                ],
            )
        } else {
            (
                "import3.allow.phone",
                [
                    ("import3.allow.phone.1", None),
                    ("import3.allow.phone.2", None),
                    ("import3.allow.phone.3", Some("import3.allow.phone.3.b")),
                ],
            )
        }
    }
}

/// Every text key of this file (checked against en.json).
pub const KEYS: &[&str] = &[
    "import3.allow.iphone",
    "import3.allow.iphone.1",
    "import3.allow.iphone.2",
    "import3.allow.iphone.2.b",
    "import3.allow.iphone.3",
    "import3.allow.phone",
    "import3.allow.phone.1",
    "import3.allow.phone.2",
    "import3.allow.phone.3",
    "import3.allow.phone.3.b",
    "import3.phone",
    "import3.whose.help",
    "import3.whose.icloud",
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn t() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    fn two() -> Vec<Phone> {
        phones(&json!({"cable": [
            {"id": "a", "name": "Pixel 8", "kind": "phone", "whose": null},
            {"id": "b", "name": "", "kind": "iphone", "whose": "Blue phone"},
            {"name": "no id"},
        ]}))
    }

    #[test]
    fn a_phone_stands_beside_the_disks() {
        let v = two();
        assert_eq!(v.len(), 2);
        assert!(!v[0].apple && v[1].apple);
        let m = v[1].media(&t());
        assert_eq!(
            (m.label.as_deref(), m.kind.as_deref()),
            (Some("Phone"), Some(KIND))
        );
        assert!(phones(&json!({})).is_empty());
    }

    #[test]
    fn whose_phone_begins_with_what_was_said_last_time() {
        let v = two();
        assert_eq!(v[0].first_name(&t()), "Pixel 8");
        assert_eq!(v[1].first_name(&t()), "Blue phone");
        let known = ["Pixel 8".to_string(), "Galaxy S23".to_string()];
        assert_eq!(
            v[0].names(&t(), "Pixel 8", &known),
            ["Pixel 8", "Galaxy S23"]
        );
        // One the person just typed stays in the list.
        assert_eq!(
            v[1].names(&t(), "New one", &known),
            ["Phone", "Blue phone", "Pixel 8", "Galaxy S23", "New one"]
        );
        assert!(v[1].help(&t()).contains("iCloud") && !v[0].help(&t()).contains("iCloud"));
    }

    #[test]
    fn every_text_is_there() {
        for k in KEYS {
            assert!(t().get(k).is_some(), "{k}");
        }
        for p in two() {
            let (title, steps) = p.allow();
            let all = steps.iter().flat_map(|(k, b)| [Some(*k), *b]).flatten();
            for k in all.chain([title]) {
                assert!(KEYS.contains(&k), "{k}");
            }
            // The word of the phone has its place in the step.
            for (k, b) in steps {
                assert_eq!(t().t(k).contains("{word}"), b.is_some(), "{k}");
            }
        }
    }
}
