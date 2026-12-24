// SPDX-License-Identifier: AGPL-3.0-or-later
//! Who may sign in to the gallery from a phone (ADR 0073). The photo service
//! has one family account; alpd stands before its sign-in, so that every
//! phone has a password of its own:
//!
//! - a paired phone: the random password made at its approval. Its hash is
//!   in the signed device register, so removing the phone ends it, and it
//!   counts only together with that phone's certificate.
//! - any other phone (the Immich app without pairing, or a paired phone that
//!   signs in again): a password shown on the screen that lets one phone in,
//!   once. It is only in alpd's memory.
//!
//! No own cryptography: `openssl passwd -6` makes the hashes.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::fail::Fail;
use crate::{immich, index, pairing};

/// How long a password on the screen that nobody used is good.
const OFFER_FOR: Duration = Duration::from_secs(24 * 3600);
/// How long the phone that used one may repeat it: the answer to its
/// sign-in can get lost on the way.
const REPEAT_FOR: Duration = Duration::from_secs(5 * 60);

/// A new random password that is easy to type.
pub fn new_password() -> Result<Zeroizing<String>, Fail> {
    let r = immich::random_bytes::<12>()?;
    Ok(Zeroizing::new(index::easy_password(r.as_ref())))
}

/// What the register keeps of a password.
pub fn hash(password: &str) -> Result<String, Fail> {
    index::crypt(password, None).map_err(|e| {
        Fail::new(
            "pair.failed",
            format!("The phone's password could not be made: {e}."),
        )
    })
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn matches(password: &str, hash: &str) -> bool {
    index::crypt_salt(hash)
        .and_then(|salt| index::crypt(password, Some(salt)).ok())
        .is_some_and(|h| same(&h, hash))
}

/// The phone that asks, as nginx saw it.
#[derive(Clone, PartialEq, Eq)]
pub struct Phone {
    /// Its certificate's serial, when it has one on the allowlist.
    pub serial: Option<String>,
    pub address: String,
    pub model: String,
}

struct Use {
    id: u64,
    phone: Phone,
    at: Instant,
    /// The sign-in it got; `None` while the photo service is being asked.
    token: Option<Zeroizing<String>>,
}

struct Offer {
    password: Zeroizing<String>,
    made: Instant,
    used: Option<Use>,
}

/// The passwords shown on the screen.
#[derive(Default)]
struct Offers {
    list: Vec<Offer>,
    uses: u64,
}

impl Offers {
    fn tidy(&mut self) {
        self.list.retain(|o| match &o.used {
            None => o.made.elapsed() < OFFER_FOR,
            Some(u) => u.at.elapsed() < REPEAT_FOR,
        });
    }

    /// The password to show now: the same until a phone used it.
    fn current(&mut self) -> Result<Zeroizing<String>, Fail> {
        self.tidy();
        if let Some(o) = self.list.iter().find(|o| o.used.is_none()) {
            return Ok(o.password.clone());
        }
        let password = new_password()?;
        self.list.push(Offer {
            password: password.clone(),
            made: Instant::now(),
            used: None,
        });
        Ok(password)
    }

    /// `phone` typed `password`: the number of this use, for [`Offers::settle`].
    /// From here on no other phone can use it.
    fn take(&mut self, password: &str, phone: &Phone) -> Option<u64> {
        self.tidy();
        let o = self.list.iter_mut().find(|o| same(&o.password, password))?;
        match &o.used {
            Some(u) => (u.phone == *phone).then_some(u.id),
            None => {
                self.uses += 1;
                o.used = Some(Use {
                    id: self.uses,
                    phone: phone.clone(),
                    at: Instant::now(),
                    token: None,
                });
                Some(self.uses)
            }
        }
    }

    /// A phone was removed: no password that was used is good any longer.
    fn forget_used(&mut self) {
        self.list.retain(|o| o.used.is_none());
    }

    /// The photo service answered use `id`: with a sign-in the password is
    /// used up; without one it stays good. Returned: the sign-in to end now,
    /// if any. `Err`: that use is over (a phone was removed meanwhile, or an
    /// earlier try gave the password back), so the new sign-in ends too.
    fn settle(
        &mut self,
        id: u64,
        token: Option<&Zeroizing<String>>,
    ) -> Result<Option<Zeroizing<String>>, ()> {
        let o = self
            .list
            .iter_mut()
            .find(|o| o.used.as_ref().is_some_and(|u| u.id == id))
            .ok_or(())?;
        let used = o.used.as_mut().ok_or(())?;
        match token {
            Some(t) => Ok(used.token.replace(t.clone())),
            None => {
                if used.token.is_none() {
                    o.used = None;
                }
                Ok(None)
            }
        }
    }
}

static OFFERS: Mutex<Offers> = Mutex::new(Offers {
    list: Vec::new(),
    uses: 0,
});

fn offers() -> std::sync::MutexGuard<'static, Offers> {
    OFFERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The password the screen shows for the next phone.
pub fn offer() -> Result<Zeroizing<String>, Fail> {
    offers().current()
}

/// A phone was removed. If it came in with a password of the screen, it may
/// not repeat that; nor may a sign-in that is still under way end well.
pub fn phone_removed() {
    offers().forget_used();
}

/// May `phone` sign in with `password`? Then `ask` signs it in at the photo
/// service and returns its answer and the new sign-in's token, if it made
/// one. `None`: a wrong password.
pub fn sign_in<T>(
    phone: &Phone,
    password: &str,
    ask: impl FnOnce() -> (T, Option<Zeroizing<String>>),
) -> Option<T> {
    sign_in_with(Path::new(immich::TLS_DIR), phone, password, ask)
}

fn sign_in_with<T>(
    register: &Path,
    phone: &Phone,
    password: &str,
    ask: impl FnOnce() -> (T, Option<Zeroizing<String>>),
) -> Option<T> {
    // nginx may still have the old list for a moment, and a phone can be
    // removed while the photo service is asked: it gets nothing either way.
    let still_listed = || match &phone.serial {
        None => Some(None),
        Some(s) => pairing::listed(s, register).map(Some),
    };
    let listed = still_listed()?;
    let end = |token: Option<Zeroizing<String>>| {
        if let Some(t) = token {
            immich::sign_out_token(&t);
        }
    };
    if listed
        .and_then(|d| d.signin)
        .is_some_and(|h| matches(password, &h))
    {
        let (answer, token) = ask();
        if still_listed().is_none() {
            end(token);
            return None;
        }
        return Some(answer);
    }
    let id = offers().take(password, phone)?;
    let (answer, token) = ask();
    let settled = offers().settle(id, token.as_ref());
    let over = settled.is_err() && token.is_some();
    end(settled.unwrap_or(None));
    if over || still_listed().is_none() {
        end(token);
        return None;
    }
    Some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn phone(serial: Option<&str>, model: &str) -> Phone {
        Phone {
            serial: serial.map(str::to_string),
            address: "192.0.2.7".into(),
            model: model.into(),
        }
    }

    /// What the photo service answers in these tests.
    fn yes() -> (u16, Option<Zeroizing<String>>) {
        (201, Some(Zeroizing::new("a token".into())))
    }

    #[test]
    fn each_paired_phone_has_its_own_password_until_it_is_removed() {
        let dir = std::env::temp_dir().join(format!("alp-phonelogin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (a, b) = (new_password().unwrap(), new_password().unwrap());
        assert_ne!(*a, *b);
        let line = |serial: &str, h: Option<&str>, revoked: bool| {
            let entry = json!({"serial": serial, "revoked": revoked, "signin": h});
            format!("{}\n", json!({"entry": entry}))
        };
        let (ha, hb) = (hash(&a).unwrap(), hash(&b).unwrap());
        assert!(!ha.contains(a.as_str()));
        let both = line("AA", Some(&ha), false) + &line("BB", Some(&hb), false);
        let register = dir.join("devices.jsonl");
        fs::write(&register, both.clone() + &line("CC", None, false)).unwrap();
        let ask = |serial, pw: &str| sign_in_with(&dir, &phone(serial, "x"), pw, yes);
        assert_eq!(ask(Some("AA"), &a), Some(201));
        assert_eq!(ask(Some("AA"), &a), Some(201), "again, any time");
        assert_eq!(ask(Some("BB"), &b), Some(201));
        assert_eq!(ask(Some("BB"), &a), None, "another phone's password");
        assert_eq!(ask(None, &a), None, "without the phone's certificate");
        assert_eq!(ask(Some("CC"), &a), None, "a phone from before");
        assert_eq!(ask(Some("CC"), ""), None);
        assert_eq!(ask(Some("DD"), &a), None, "a phone not on the list");
        fs::write(&register, both + &line("AA", Some(&ha), true)).unwrap();
        assert_eq!(ask(Some("AA"), &a), None, "removed");
        assert_eq!(ask(None, &a), None, "removed, without its certificate");
        assert_eq!(ask(Some("BB"), &b), Some(201), "the other phone goes on");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_password_on_the_screen_lets_one_phone_in_once() {
        let mut o = Offers::default();
        let token = |t: &str| Zeroizing::new(t.to_string());
        let pw = o.current().unwrap();
        assert_eq!(*o.current().unwrap(), *pw, "the page shows the same one");
        let (one, two) = (phone(None, "One"), phone(None, "Two"));
        assert!(o.take("wrong", &one).is_none());
        assert!(o.take("", &one).is_none());
        // The photo service did not answer: the password stays good.
        let first = o.take(&pw, &one).unwrap();
        assert!(o.take(&pw, &two).is_none(), "taken by the first phone");
        assert!(o.settle(first, None).unwrap().is_none());
        let id = o.take(&pw, &two).unwrap();
        // A second try of the first phone that ends only now gets nothing.
        assert!(o.settle(first, Some(&token("late"))).is_err());
        assert!(o.settle(id, Some(&token("first"))).unwrap().is_none());
        // Its answer got lost: the same phone may repeat, and the sign-in
        // nobody holds is ended.
        let id = o.take(&pw, &two).unwrap();
        let before = o.settle(id, Some(&token("second"))).unwrap().unwrap();
        assert_eq!(before.as_str(), "first");
        assert!(o.take(&pw, &one).is_none());
        assert_ne!(*o.current().unwrap(), *pw, "the next phone gets a new one");
        // Later not even the same phone.
        if let Some(old) = Instant::now().checked_sub(REPEAT_FOR) {
            o.list[0].used.as_mut().unwrap().at = old;
            assert!(o.take(&pw, &two).is_none());
        }
    }

    #[test]
    fn a_removed_phone_cannot_repeat_a_password_of_the_screen() {
        let mut o = Offers::default();
        let token = Zeroizing::new("t".to_string());
        let one = phone(None, "One");
        let pw = o.current().unwrap();
        let id = o.take(&pw, &one).unwrap();
        assert!(o.settle(id, Some(&token)).is_ok());
        let next = o.current().unwrap();
        // It asks again while it is removed: that sign-in ends too.
        let id = o.take(&pw, &one).unwrap();
        o.forget_used();
        assert!(o.settle(id, Some(&token)).is_err());
        assert!(o.take(&pw, &one).is_none());
        assert_eq!(*o.current().unwrap(), *next, "the screen's one stays good");
    }

    #[test]
    fn a_removed_phone_cannot_use_a_password_on_the_screen() {
        let dir = std::env::temp_dir().join(format!("alp-phoneoffer-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let entry = json!({"serial": "AA", "revoked": true});
        let line = json!({"entry": entry}).to_string();
        fs::write(dir.join("devices.jsonl"), line).unwrap();
        let pw = offer().unwrap();
        assert_eq!(sign_in_with(&dir, &phone(Some("AA"), "x"), &pw, yes), None);
        assert_eq!(sign_in_with(&dir, &phone(None, "x"), &pw, yes), Some(201));
        fs::remove_dir_all(&dir).unwrap();
    }
}
