// SPDX-License-Identifier: AGPL-3.0-or-later
//! The colours a person can choose in Settings > Display (demo 0.70): the
//! one of buttons and switches, and those of Home and of the lock screen.
//!
//! alpd keeps names, never colour codes; what each looks like in dark and
//! in light stands here. Pure, no GTK.

use serde_json::Value;

/// Buttons and switches (`S.acc`): the name and the colour.
pub const ACCENTS: [(&str, &str); 7] = [
    ("pine", "#1f5c50"),
    ("blue", "#3584e4"),
    ("green", "#239460"),
    ("violet", "#c061cb"),
    ("pink", "#e66a9b"),
    ("teal", "#23918c"),
    ("grey", "#8f8f98"),
];

/// The pine green is lighter on the dark paper (demo `setAcc`).
const PINE_DARK: &str = "#2a7a67";

/// What Home and the lock screen stand on (`wallpapers23`): the name, light,
/// dark. The landscape is the picture under every page, so its "colour" is
/// none.
pub const PAPERS: [(&str, &str, &str); 6] = [
    (LANDSCAPE, "transparent", "transparent"),
    ("sky", "#d7eafa", "#17334c"),
    ("lavender", "#e5ddf8", "#332851"),
    ("mint", "#d7f0e6", "#173b35"),
    ("rose", "#f8dfe9", "#452639"),
    ("slate", "#e2e7ef", "#263343"),
];

/// The paper that is a picture and no colour.
pub const LANDSCAPE: &str = "landscape";

/// What is chosen: places in the lists above.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colours {
    pub accent: usize,
    pub home: usize,
    pub lock: usize,
}

impl Colours {
    /// As the demo starts.
    pub const DEFAULT: Colours = Colours {
        accent: 0,
        home: 0,
        lock: 0,
    };

    /// From alpd's state.
    pub fn from_state(w: &Value) -> Self {
        let p = &w["prefs"];
        let paper = |k: &str| PAPERS.iter().position(|x| Some(x.0) == p[k].as_str());
        Colours {
            accent: ACCENTS
                .iter()
                .position(|x| Some(x.0) == p["accent"].as_str())
                .unwrap_or(Self::DEFAULT.accent),
            home: paper("home_color").unwrap_or(Self::DEFAULT.home),
            lock: paper("lock_color").unwrap_or(Self::DEFAULT.lock),
        }
    }

    /// The named colours of the style sheet.
    pub fn css(self, dark: bool) -> String {
        let accent = accent(self.accent, dark);
        let mut css =
            format!("@define-color a_acc {accent}; @define-color a_acc_fg {ON_ACCENT};\n");
        // The colour stands behind Home and its windows, and behind the lock
        // screen, in place of the landscape.
        for (page, n) in [("on-home", self.home), ("on-lock", self.lock)] {
            if PAPERS[n.min(PAPERS.len() - 1)].0 != LANDSCAPE {
                css.push_str(&format!(
                    "window.alp.{page} {{ background-image: none; background-color: {}; }}\n",
                    paper(n, dark)
                ));
            }
        }
        // The round buttons to choose from ([`swatch`]).
        let mut one = |class: String, colour: &str| {
            css.push_str(&format!(
                ".alp button.swatch.{class}:not(.flat):not(.suggested-action)\
                 :not(.destructive-action):not(.glass-btn) \
                 {{ background-color: {colour}; background-image: none; }}\n"
            ));
        };
        for n in 0..ACCENTS.len() {
            one(swatch(Kind::Accent, n), self::accent(n, dark));
        }
        // The landscape's button has the picture itself (style/scenery.rs).
        for n in (0..PAPERS.len()).filter(|n| PAPERS[*n].0 != LANDSCAPE) {
            one(swatch(Kind::Home, n), paper(n, dark));
        }
        css
    }

    pub fn of(self, k: Kind) -> usize {
        match k {
            Kind::Accent => self.accent,
            Kind::Home => self.home,
            Kind::Lock => self.lock,
        }
    }

    pub fn with(mut self, k: Kind, n: usize) -> Self {
        *match k {
            Kind::Accent => &mut self.accent,
            Kind::Home => &mut self.home,
            Kind::Lock => &mut self.lock,
        } = n;
        self
    }
}

/// The three colours to choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Accent,
    Home,
    Lock,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Accent, Kind::Home, Kind::Lock];

    /// The key of alpd's `prefs`.
    pub fn pref(self) -> &'static str {
        match self {
            Kind::Accent => "accent",
            Kind::Home => "home_color",
            Kind::Lock => "lock_color",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Kind::Accent => "look.accent",
            Kind::Home => "look.home",
            Kind::Lock => "look.lock",
        }
    }

    /// The names alpd knows, in the order they are shown.
    pub fn names(self) -> Vec<&'static str> {
        match self {
            Kind::Accent => ACCENTS.iter().map(|a| a.0).collect(),
            Kind::Home | Kind::Lock => PAPERS.iter().map(|p| p.0).collect(),
        }
    }

    /// The text key of a colour's name.
    pub fn name_key(self, name: &str) -> String {
        match self {
            Kind::Accent => format!("look.accent.{name}"),
            Kind::Home | Kind::Lock => format!("look.paper.{name}"),
        }
    }
}

/// The style class of a round button to choose a colour.
pub fn swatch(k: Kind, n: usize) -> String {
    match k {
        Kind::Accent => format!("sw-acc-{n}"),
        Kind::Home | Kind::Lock => format!("sw-paper-{n}"),
    }
}

/// The accent colour in dark or light.
fn accent(n: usize, dark: bool) -> &'static str {
    match ACCENTS[n.min(ACCENTS.len() - 1)] {
        ("pine", _) if dark => PINE_DARK,
        (_, colour) => colour,
    }
}

/// The colour of a paper in dark or light.
pub fn paper(n: usize, dark: bool) -> &'static str {
    let p = PAPERS[n.min(PAPERS.len() - 1)];
    if dark { p.2 } else { p.1 }
}

/// The text on a button of the accent colour: white on every one of them, as
/// in the demo.
pub const ON_ACCENT: &str = "#ffffff";

fn light(colour: &str) -> f64 {
    let part = |n: usize| {
        let v = colour
            .get(n..n + 2)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .unwrap_or(0);
        let c = f64::from(v) / 255.0;
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(1) + 0.7152 * part(3) + 0.0722 * part(5)
}

/// The contrast of two colours (`#rrggbb`), 1 to 21.
pub fn contrast(a: &str, b: &str) -> f64 {
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The person's own photos behind Home (`state.home_photos`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Behind {
    #[default]
    Colour,
    Photo {
        change: u64,
    },
    /// One after the other.
    Folder {
        change: u64,
        photos: u64,
    },
}

impl Behind {
    pub fn from_state(w: &Value) -> Self {
        let h = &w["home_photos"];
        let change = h["change"].as_u64().unwrap_or(0);
        match (h["kind"].as_str(), h["photos"].as_u64()) {
            (Some("photo"), _) => Behind::Photo { change },
            (Some("folder"), Some(photos)) if photos > 0 => Behind::Folder { change, photos },
            _ => Behind::Colour,
        }
    }

    pub fn photos(self) -> u64 {
        match self {
            Behind::Colour => 0,
            Behind::Photo { .. } => 1,
            Behind::Folder { photos, .. } => photos,
        }
    }
}

/// Every text key of the page (checked against en.json).
pub const KEYS: &[&str] = &[
    "look.accent",
    "look.accent.d",
    "look.home",
    "look.lock",
    "look.behind",
    "look.behind.colour",
    "look.behind.one",
    "look.behind.many",
    "look.behind.photo",
    "look.behind.folder",
    "look.behind.use",
    "look.folder.title",
    "look.folder.d",
    "look.folder.search",
    "look.folder.none",
    "look.accent.pine",
    "look.accent.blue",
    "look.accent.green",
    "look.accent.violet",
    "look.accent.pink",
    "look.accent.teal",
    "look.accent.grey",
    "look.paper.landscape",
    "look.paper.sky",
    "look.paper.lavender",
    "look.paper.mint",
    "look.paper.rose",
    "look.paper.slate",
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_from_alpd_become_colours() {
        assert_eq!(Colours::from_state(&json!({})), Colours::DEFAULT);
        let c = Colours::from_state(
            &json!({"prefs": {"accent": "teal", "home_color": "mint", "lock_color": "x"}}),
        );
        assert_eq!((c.accent, c.home, c.lock), (5, 3, 0));
        let home = |dark, colour: &str| {
            let rule = "window.alp.on-home { background-image: none; background-color: ";
            assert!(c.css(dark).contains(&format!("{rule}{colour}; }}")));
        };
        home(true, "#173b35");
        home(false, "#d7f0e6");
        // The landscape stays behind the lock screen.
        assert!(!c.css(false).contains("window.alp.on-lock"));
    }

    #[test]
    fn a_coloured_button_has_white_words() {
        for accent in 0..ACCENTS.len() {
            let c = Colours {
                accent,
                ..Colours::DEFAULT
            };
            for dark in [true, false] {
                assert!(c.css(dark).contains("a_acc_fg #ffffff;"));
            }
        }
    }

    #[test]
    fn words_can_be_read_on_every_button() {
        for (n, (name, _)) in ACCENTS.iter().enumerate() {
            for dark in [true, false] {
                assert!(contrast(accent(n, dark), ON_ACCENT) >= 3.0, "{name}");
            }
        }
    }

    #[test]
    fn words_can_be_read_on_every_paper() {
        // The page's own text on Home and the lock screen.
        for (name, day, night) in PAPERS.into_iter().filter(|p| p.0 != LANDSCAPE) {
            assert!(contrast(day, "#16302f") >= 7.0, "{name}");
            assert!(contrast(day, "#435a55") >= 4.5, "{name}");
            assert!(contrast(night, "#f1f4ee") >= 7.0, "{name}");
            assert!(contrast(night, "#b9c6bf") >= 4.5, "{name}");
        }
    }

    #[test]
    fn a_folder_counts_its_photos() {
        let b = |v| Behind::from_state(&json!({ "home_photos": v }));
        assert_eq!(b(json!(null)), Behind::Colour);
        assert_eq!(
            b(json!({"kind": "photo", "photos": 1, "change": 3})).photos(),
            1
        );
        assert_eq!(
            b(json!({"kind": "folder", "photos": 40, "change": 3})).photos(),
            40
        );
        assert_eq!(b(json!({"kind": "folder", "photos": 0})), Behind::Colour);
    }
}
