// crates/alp-screen/src/secretfolder.rs
//
// Pure‑logic implementation of the secret folder feature.
// The module keeps track of state, password and a back‑off
// counter that shares the same type used by the real sign‑in
// logic.  No cryptography is performed here; it is suitable
// for unit testing and for the real application to wrap around.
//
// The module is intentionally minimal and uses only std and
// serde_json (for potential future serialization).

use std::fmt;

/// Back‑off counter used by the sign‑in logic.
///
/// The real application defines a more sophisticated type; here
/// we provide a minimal stub that is sufficient for unit tests.
/// The field is intentionally unused, but we keep it so that the
/// same type can be shared.
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
struct Backoff {
    counter: u32,
}

/// Current state of the secret folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// The folder has not been created yet.
    NotCreated,
    /// The folder exists but is locked.
    Locked,
    /// The folder is unlocked and ready for use.
    Unlocked,
    /// The folder is in a failed state after a wrong‑password
    /// attempt.  The real back‑off counter is still stored in the
    /// struct but not updated here.
    Failed,
}

/// Errors that can occur while operating on a `SecretFolder`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Operation attempted on a folder that is not yet created.
    NotCreated,
    /// Operation attempted on a folder that is already created.
    AlreadyCreated,
    /// Wrong password supplied.
    WrongPassword,
    /// Folder is in a failed state.
    FailedState,
    /// Confirmation token missing or incorrect.
    MissingConfirmation,
    /// Folder already deleted.
    AlreadyDeleted,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotCreated => write!(f, "folder not created"),
            Error::AlreadyCreated => write!(f, "folder already created"),
            Error::WrongPassword => write!(f, "wrong password"),
            Error::FailedState => write!(f, "folder in failed state"),
            Error::MissingConfirmation => write!(f, "missing confirmation"),
            Error::AlreadyDeleted => write!(f, "folder already deleted"),
        }
    }
}

impl std::error::Error for Error {}

/// Pure‑logic representation of a secret folder.
///
/// The folder does not interact with the file system; it only
/// keeps state in memory.  The real implementation would wrap
/// this struct and perform I/O around it.
#[derive(Debug, Clone)]
pub struct SecretFolder {
    state: State,
    password: Option<String>,
    #[allow(dead_code)]
    backoff: Backoff,
}

impl SecretFolder {
    /// Creates a new, uninitialised folder.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            state: State::NotCreated,
            password: None,
            backoff: Backoff::default(),
        }
    }

    /// Returns the current state.
    pub fn state(&self) -> State {
        self.state.clone()
    }

    /// Creates the folder with the supplied password.
    pub fn create(&mut self, password: &str) -> Result<(), Error> {
        match self.state {
            State::NotCreated => {
                self.password = Some(password.to_string());
                self.state = State::Locked;
                Ok(())
            }
            _ => Err(Error::AlreadyCreated),
        }
    }

    /// Unlocks the folder if the password matches.
    pub fn unlock(&mut self, password: &str) -> Result<(), Error> {
        match self.state {
            State::Locked => {
                if let Some(ref stored) = self.password {
                    if stored == password {
                        self.state = State::Unlocked;
                        Ok(())
                    } else {
                        // In the real implementation the back‑off counter
                        // would be updated here.  We simply switch to the
                        // failed state.
                        self.state = State::Failed;
                        Err(Error::WrongPassword)
                    }
                } else {
                    // This should never happen – a locked folder must
                    // have a password.
                    Err(Error::WrongPassword)
                }
            }
            State::Unlocked => Ok(()),
            State::NotCreated => Err(Error::NotCreated),
            State::Failed => Err(Error::FailedState),
        }
    }

    /// Locks the folder again.
    pub fn lock(&mut self) -> Result<(), Error> {
        match self.state {
            State::Unlocked => {
                self.state = State::Locked;
                Ok(())
            }
            State::Locked => Ok(()),
            State::NotCreated => Err(Error::NotCreated),
            State::Failed => Err(Error::FailedState),
        }
    }

    /// Deletes the folder.  Requires the correct password and a
    /// confirmation token ("CONFIRM").  The folder reverts to
    /// `NotCreated`.
    pub fn delete(&mut self, password: &str, confirm_token: &str) -> Result<(), Error> {
        if confirm_token != "CONFIRM" {
            return Err(Error::MissingConfirmation);
        }

        match self.state {
            State::Locked | State::Unlocked => {
                if let Some(ref stored) = self.password {
                    if stored == password {
                        self.password = None;
                        self.state = State::NotCreated;
                        Ok(())
                    } else {
                        Err(Error::WrongPassword)
                    }
                } else {
                    Err(Error::WrongPassword)
                }
            }
            State::NotCreated => Err(Error::AlreadyDeleted),
            State::Failed => Err(Error::FailedState),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(dead_code)]
    fn create_folder() -> SecretFolder {
        let mut folder = SecretFolder::new();
        // Attempting to create twice should fail.
        assert_eq!(folder.create("secret").unwrap(), ());
        folder
    }

    #[test]
    fn test_create_unlock_lock_delete_success() {
        let mut folder = SecretFolder::new();
        assert_eq!(folder.create("mypwd").unwrap(), ());
        assert_eq!(folder.unlock("mypwd").unwrap(), ());
        assert_eq!(folder.state(), State::Unlocked);
        assert_eq!(folder.lock().unwrap(), ());
        assert_eq!(folder.state(), State::Locked);
        assert_eq!(folder.delete("mypwd", "CONFIRM").unwrap(), ());
        assert_eq!(folder.state(), State::NotCreated);
    }

    #[test]
    fn test_wrong_password_fails() {
        let mut folder = SecretFolder::new();
        folder.create("pwd").unwrap();
        assert_eq!(folder.unlock("wrong").unwrap_err(), Error::WrongPassword);
        assert_eq!(folder.state(), State::Failed);
        // In failed state, further operations fail
        assert_eq!(folder.unlock("pwd").unwrap_err(), Error::FailedState);
        assert_eq!(folder.lock().unwrap_err(), Error::FailedState);
    }

    #[test]
    fn test_delete_requires_confirmation() {
        let mut folder = SecretFolder::new();
        folder.create("pwd").unwrap();
        assert_eq!(
            folder.delete("pwd", "NOPE").unwrap_err(),
            Error::MissingConfirmation
        );
        // Correct confirmation
        folder.unlock("pwd").unwrap();
        folder.lock().unwrap();
        assert_eq!(folder.delete("pwd", "CONFIRM").unwrap(), ());
    }

    #[test]
    fn test_delete_wrong_password() {
        let mut folder = SecretFolder::new();
        folder.create("pwd").unwrap();
        assert_eq!(
            folder.delete("wrong", "CONFIRM").unwrap_err(),
            Error::WrongPassword
        );
        // Folder still exists
        assert_eq!(folder.state(), State::Locked);
    }

    #[test]
    fn test_delete_already_deleted() {
        let mut folder = SecretFolder::new();
        assert_eq!(
            folder.delete("pwd", "CONFIRM").unwrap_err(),
            Error::AlreadyDeleted
        );
    }
}
