// SPDX-License-Identifier: AGPL-3.0-or-later
//! The index on the boot stick (owner decisions 2026-10-19, ADR 0011): a
//! partition that `systemd-repart` adds in the stick's free space (the boot
//! stick only, never another disk), LUKS2 unlocked with the password the
//! user chooses at first start (cryptsetup defaults: argon2id), Btrfs with
//! zstd compression inside. It holds Immich's database and thumbnails, the
//! archive's key file and other secrets, so the stick alone no longer opens
//! the archive. No own cryptography: cryptsetup does it; the password goes
//! to cryptsetup's stdin only (never argv, environment or a log).
//!
//! No TPM auto-unlock (owner decision 2026-12-12; the 2026-10-19 item 2 and
//! ADR 0012 are reversed). Old text kept for history: when the
//! computer has a TPM 2.0 chip, `systemd-cryptenroll` adds a key slot sealed
//! to PCR 7 (Secure Boot state; see `TPM_PCRS` for why not PCR 4). The
//! password slot stays as the fallback; after a password unlock the TPM slot
//! is made again. Binding to the exact system image needs signed PCR 11
//! policies, which come with image signing.
//!
//! Where the index lives is one config value (`index.toml` on the stick:
//! the partition's PARTUUID); the mount point stays the same, so moving the
//! index later is a copy plus a config change.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use alp_crypto::hide::hide_bytes;
use alp_hw::inspect::blockdev::UNFINISHED_LABEL;
use alp_hw::{DiskInfo, PartitionInfo, inspect};

use crate::archive::STATE_DIR;
use crate::fail::Fail;

/// Where the unlocked index is mounted (fixed; the device is configured).
pub const MNT: &str = "/var/lib/alp-index";
const MAPPER: &str = "alp-index";
/// systemd-repart definition that adds the index partition (image tree).
pub const REPART_DIR: &str = "/usr/lib/alp/repart-index.d";
/// The same with two empty root slots for updates in place before the
/// index (ADR 0026): used on a stick with room for them.
pub const REPART_UPDATE_DIR: &str = "/usr/lib/alp/repart-update.d";
/// The smallest stick that gets update slots: what is sold as "32 GB". The
/// slots take 12.2 GiB; a smaller stick keeps all its room for the index
/// and is updated by writing it again.
pub const UPDATE_STICK_MIN: u64 = 28 << 30;

/// The repart definitions for a first start on a stick of `bytes`.
pub fn repart_dir(bytes: Option<u64>) -> &'static str {
    if bytes.is_some_and(|b| b >= UPDATE_STICK_MIN) {
        REPART_UPDATE_DIR
    } else {
        REPART_DIR
    }
}

/// The size of the whole disk `disk` (kernel name), from sysfs.
fn disk_bytes(disk: &str) -> Option<u64> {
    let sectors: u64 = fs::read_to_string(format!("/sys/block/{disk}/size"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    sectors.checked_mul(512)
}
/// GPT type of the index partition (ALP-OS's own, see the repart file).
pub const TYPE_UUID: &str = "A3E1C6B2-5B7E-4F0A-9C1D-6B2F0E8A4D11";
pub const LABEL: &str = "alp-index";
pub const MIN_PASSWORD: usize = 8;
pub const MAX_PASSWORD: usize = 128;
/// With a typed password, cryptsetup must not try the systemd-tpm2 token
/// (an external token plugin): `open --test-passphrase` then succeeded with
/// any password on a TPM stick, so sign-in and recovery/create took a wrong
/// one (CI run 41687210234, T-LIVE-02 TPM case). Also on reencrypt and
/// luksAddKey, which take the typed secret as proof (security review F1).
pub const NO_TOKENS: &str = "--disable-external-tokens";
/// Argon2id memory for the password slot, KiB. cryptsetup's default is up
/// to 1 GiB; Immich needs that RAM on a 4 GB computer, and every sign-in
/// checks the password with it (ADR 0012).
const PBKDF_MEMORY_KIB: &str = "262144";

fn config_path() -> PathBuf {
    Path::new(STATE_DIR).join("live/index.toml")
}

/// Path inside the unlocked index.
pub fn path(rel: &str) -> PathBuf {
    Path::new(MNT).join(rel)
}

pub(crate) fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let o = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        Err(format!(
            "{cmd} failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    }
}

/// [`run_stdin`] for other modules (archive recovery keys).
pub(crate) fn run_stdin_pub(cmd: &str, args: &[&str], secret: &str) -> Result<String, String> {
    run_stdin(cmd, args, secret)
}

/// Run `cmd` with `secret` on stdin (no newline added), nothing on argv.
fn run_stdin(cmd: &str, args: &[&str], secret: &str) -> Result<String, String> {
    run_stdin_at(None, cmd, args, secret)
}

/// Where `cryptsetup reencrypt` keeps its temporary header: it writes
/// `LUKS2-temp-<uuid>.new` into its working folder, and alpd's is `/` (the
/// read-only system: CI run 41680533220 failed there). Memory only, root only.
const REENCRYPT_DIR: &str = "/run/alp/reencrypt";

fn reencrypt_dir() -> Result<&'static str, String> {
    use std::os::unix::fs::DirBuilderExt;
    let _ = fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(REENCRYPT_DIR);
    if !Path::new(REENCRYPT_DIR).is_dir() {
        return Err(format!("{REENCRYPT_DIR} could not be made"));
    }
    Ok(REENCRYPT_DIR)
}

fn run_stdin_at(
    dir: Option<&str>,
    cmd: &str,
    args: &[&str],
    secret: &str,
) -> Result<String, String> {
    let mut c = Command::new(cmd);
    if let Some(d) = dir {
        c.current_dir(d);
    }
    let mut c = c
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{cmd}: {e}"))?;
    // Waited for also when it did not take its input: a program that ended
    // is said by its own words, and none stays behind.
    let wrote = c
        .stdin
        .take()
        .map_or(Ok(()), |mut i| i.write_all(secret.as_bytes()));
    let o = c.wait_with_output().map_err(|e| format!("{cmd}: {e}"))?;
    if o.status.success() {
        wrote.map_err(|e| format!("{cmd}: {e}"))?;
    }
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        Err(format!(
            "{cmd} failed ({}): {}",
            o.status,
            hide_bytes(o.stderr.trim_ascii(), secret.as_bytes())
        ))
    }
}

/// The password rules shown to the user: 8 to 128 characters, no control
/// characters (they cannot be typed reliably).
pub fn check_password(pw: &str) -> Result<(), Fail> {
    let n = pw.chars().count();
    if n < MIN_PASSWORD {
        return Err(Fail::new(
            "password.too_short",
            format!("Please use at least {MIN_PASSWORD} characters."),
        ));
    }
    if n > MAX_PASSWORD || pw.chars().any(char::is_control) {
        return Err(Fail::new(
            "password.invalid",
            "Please use only letters, digits, spaces and punctuation (at most 128).",
        ));
    }
    Ok(())
}

fn config() -> Option<toml::Table> {
    fs::read_to_string(config_path()).ok()?.parse().ok()
}

/// The configured index partition (PARTUUID), if set up.
pub fn configured() -> Option<String> {
    config()?.get("partuuid")?.as_str().map(str::to_string)
}

fn set_config(key: &str, value: toml::Value) -> Result<(), String> {
    change_config(&config_path(), |t| {
        t.insert(key.into(), value);
    })
}

/// Changes the settings in `at`, one change at a time. Only a file that is
/// not there counts as empty: one that cannot be read keeps what it says, or
/// one failed read would leave the new line alone in it, and the next start
/// would not find its index.
fn change_config(at: &Path, change: impl FnOnce(&mut toml::Table)) -> Result<(), String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut t: toml::Table = match fs::read_to_string(at) {
        Ok(s) => s
            .parse()
            .map_err(|_| format!("{}: not readable; it was not changed", at.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(e) => return Err(format!("{}: {e}; it was not changed", at.display())),
    };
    change(&mut t);
    write_atomic(at, &t.to_string())
}

/// Protection levels (ADR 0016), kept in the plain config: `none` (no
/// password, nothing encrypted), `console` (a password for the console only,
/// nothing encrypted). Anything else, or nothing, is an encrypted index
/// (`password`, or `strong` with serious encryption). A wrong value written
/// on the stick cannot expose anything: an encrypted index does not mount
/// as a plain one.
pub fn protection() -> &'static str {
    let said = config().and_then(|t| t.get("protection")?.as_str().map(str::to_string));
    match said.as_deref() {
        Some("none") if partition_is_plain() => "none",
        Some("console") if partition_is_plain() => "console",
        _ if is_open() && serious() => "strong",
        _ => "password",
    }
}

static PLAIN_CACHE: std::sync::Mutex<Option<(String, bool)>> = std::sync::Mutex::new(None);

/// The plain config is on the stick and can be edited: an unprotected level
/// is believed only when the index partition really holds no LUKS header
/// (`cryptsetup isLuks`), so a stolen encrypted stick cannot be talked into
/// skipping its password (review of T35). Cached per partition; setup and
/// reset clear it.
fn partition_is_plain() -> bool {
    let Some(uuid) = configured() else {
        return false;
    };
    // Encrypt later runs in this process (ADR 0018): the partition is being
    // changed, and `cryptsetup isLuks` would wait for `cryptsetup reencrypt`
    // (CI: every state answer then hung). Only alpd sets the flag, and
    // `protection` leaves the config when the index is locked, so the plain
    // level stands until then.
    if encrypting() {
        return true;
    }
    {
        let c = PLAIN_CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((u, v)) = c.as_ref()
            && *u == uuid
        {
            return *v;
        }
    }
    let Ok((name, _)) = index_partition() else {
        return false;
    };
    // Asked without holding the cache: a slow answer holds only this call.
    // No answer in time counts as encrypted (never skip a password) and is
    // asked again next time.
    let code = is_luks_code(&name);
    let plain = code == Some(1);
    if matches!(code, Some(0 | 1)) {
        *PLAIN_CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((uuid, plain));
    }
    plain
}

/// The index is open and its partition really holds a LUKS header (asked
/// now, never from the plain config or a cache). For "never write an
/// encrypted archive's key into a plain index": any unclear answer (no
/// partition, `isLuks` timed out, an encryption still running) is `false`,
/// the opposite of [`protection`]'s choice (review of the 0.3 restore
/// screens).
pub fn proven_encrypted() -> bool {
    if !is_open() || encrypting() {
        return false;
    }
    let Ok((name, _)) = index_partition() else {
        return false;
    };
    is_luks_code(&name) == Some(0)
}

/// `cryptsetup isLuks` on the index partition `name`, at most 10 s: 0 a
/// LUKS header, 1 none, anything else (or nothing) no answer.
fn is_luks_code(name: &str) -> Option<i32> {
    Command::new("timeout")
        .args(["10", "cryptsetup", "isLuks", &format!("/dev/{name}")])
        .status()
        .ok()
        .and_then(|s| s.code())
}

/// Are the archive files to be encrypted? Asked when the installed pool is
/// made (ADR 0029): `Ok(false)` for `none` and `console`, `Ok(true)` for an
/// encrypted level. Unlike [`protection`] it never falls back to a level:
/// when the setting cannot be read or the index partition does not answer
/// (or disagrees with the setting), it is an error to retry, so a person
/// who chose no encryption never gets locked files by accident, and one
/// who chose encryption never gets open ones.
pub fn files_encrypted() -> Result<bool, String> {
    let cfg = match fs::read_to_string(config_path()) {
        Ok(text) => text
            .parse::<toml::Table>()
            .map(Some)
            .map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    };
    files_encrypted_from(cfg, encrypting(), || {
        let (name, _) = index_partition()?;
        match is_luks_code(&name) {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err("the system disk did not answer in time".into()),
        }
    })
}

/// [`files_encrypted`] without the machine: `cfg` the plain config (`None`:
/// none yet), `encrypting` Encrypt later running, `is_luks` whether the
/// index partition holds a LUKS header (asked only when needed).
pub(crate) fn files_encrypted_from(
    cfg: Result<Option<toml::Table>, String>,
    encrypting: bool,
    is_luks: impl FnOnce() -> Result<bool, String>,
) -> Result<bool, String> {
    if encrypting {
        return Err("encryption is being turned on right now".into());
    }
    let t = cfg
        .map_err(|e| format!("the protection setting could not be read ({e})"))?
        .ok_or("no password has been set yet")?;
    if t.get("partuuid").and_then(toml::Value::as_str).is_none() {
        return Err("no password has been set yet".into());
    }
    // Encrypted levels keep no `protection` in the plain config (`setup`,
    // Encrypt later); the unprotected ones always write theirs.
    let want = match t.get("protection").map(toml::Value::as_str) {
        None => true,
        Some(Some("none" | "console")) => false,
        Some(other) => {
            return Err(format!(
                "the protection setting is not one ALP-OS knows ({})",
                other.unwrap_or("not text")
            ));
        }
    };
    let luks = is_luks().map_err(|e| format!("the protection could not be checked ({e})"))?;
    if luks != want {
        return Err("the protection setting and the system disk disagree".into());
    }
    Ok(want)
}

fn clear_plain_cache() {
    *PLAIN_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// Encrypt later (ADR 0018) step in progress, kept in the plain config
/// while the index changes: `index`, `archive` or `cleanup`.
pub fn encrypt_step() -> Option<String> {
    config().and_then(|t| t.get("encrypt")?.as_str().map(str::to_string))
}

pub fn set_encrypt_step(step: Option<&str>) -> Result<(), String> {
    change_config(&config_path(), |t| {
        match step {
            Some(s) => t.insert("encrypt".into(), s.into()),
            None => t.remove("encrypt"),
        };
    })
}

/// Encrypt later is running in this process (ADR 0018): unlock, the TPM
/// and the plain auto-mount leave the index alone meanwhile.
static ENCRYPTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_encrypting(on: bool) {
    ENCRYPTING.store(on, std::sync::atomic::Ordering::SeqCst);
    clear_plain_cache();
}

pub fn encrypting() -> bool {
    ENCRYPTING.load(std::sync::atomic::Ordering::SeqCst)
}

/// Bytes Btrfs uses of its device (`dev_item.total_bytes`).
fn btrfs_device_bytes(dev: &str) -> Result<u64, String> {
    let out = run("btrfs", &["inspect-internal", "dump-super", dev])?;
    out.lines()
        .find_map(|l| {
            l.trim()
                .strip_prefix("dev_item.total_bytes")?
                .trim()
                .parse()
                .ok()
        })
        .ok_or_else(|| "the stick's index size could not be read".into())
}

/// A plain index whose encryption was cut off before cryptsetup began
/// (ADR 0018): give Btrfs its room back and forget the step, so the stick
/// stays as it was and encrypting can start again.
pub fn abort_unstarted_encrypt() -> Result<(), String> {
    if encrypt_step().as_deref() != Some("index") {
        return Ok(());
    }
    let (name, _) = index_partition()?;
    match is_luks_code(&name) {
        Some(0) => return Ok(()), // started: it resumes after the password
        Some(1) => {}
        // Never forgotten on a guess: the next start looks again.
        _ => return Err("the stick did not say whether it is encrypted".into()),
    }
    if !is_open() {
        return Err("the index is not open, so its room stays as it is".into());
    }
    run("btrfs", &["filesystem", "resize", "max", MNT])?;
    set_encrypt_step(None)
}

/// Does the index partition carry an unfinished LUKS2 re-encryption?
fn reencrypt_pending(dev: &str) -> bool {
    run("cryptsetup", &["luksDump", dev]).is_ok_and(|d| d.contains("online-reencrypt"))
}

/// ADR 0018 step 2-5: turn the plain index into a LUKS2 one in place with
/// cryptsetup's own re-encryption (it survives a power cut and resumes).
/// The caller stopped everything that uses the index. `say` gets progress.
pub fn encrypt_in_place(password: &str, say: &mut dyn FnMut(&str)) -> Result<(), String> {
    check_password(password).map_err(|f| f.message)?;
    let (name, _) = index_partition()?;
    let dev = format!("/dev/{name}");
    let luks = Command::new("cryptsetup")
        .args(["isLuks", &dev])
        .status()
        .is_ok_and(|s| s.success());
    if !luks {
        if !plain() {
            return Err("the index is not an unprotected one".into());
        }
        say("Making room on the stick for the lock…");
        if !is_open() {
            mount_dev(&dev)?;
        }
        // Btrfs shrinks only while mounted, and from the end: the LUKS2
        // header takes 32 MiB, moved data needs the end free.
        run("btrfs", &["filesystem", "resize", "-64M", MNT])?;
        run("sync", &["-f", MNT])?;
        run("umount", &[MNT])?;
        if is_open() {
            return Err("the index is still in use".into());
        }
        // The header's 32 MiB must be free at the end before data moves.
        let used = btrfs_device_bytes(&dev)?;
        let size: u64 = run("blockdev", &["--getsize64", &dev])?
            .trim()
            .parse()
            .map_err(|_| "the stick's index size could not be read".to_string())?;
        if used + (32 << 20) > size {
            mount_dev(&dev)?;
            let _ = run("btrfs", &["filesystem", "resize", "max", MNT]);
            return Err(
                "the index on the stick could not make room for the lock; nothing was changed"
                    .into(),
            );
        }
        say("Locking the stick with your password (this takes a while)…");
        let locked = run_stdin_at(
            Some(reencrypt_dir()?),
            "cryptsetup",
            &[
                "reencrypt",
                "--encrypt",
                "--type",
                "luks2",
                "--reduce-device-size",
                "32M",
                "--pbkdf",
                "argon2id",
                "--pbkdf-memory",
                PBKDF_MEMORY_KIB,
                "--key-file=-",
                "--batch-mode",
                &dev,
            ],
            password,
        );
        if let Err(e) = locked {
            // Nothing was locked if the header is not there: the plain index
            // comes back as it was, so the archive can be put back (CI: the
            // rollback found the index unmounted and the photos vanished).
            if !reencrypt_pending(&dev)
                && !Command::new("cryptsetup")
                    .args(["isLuks", &dev])
                    .status()
                    .is_ok_and(|s| s.success())
            {
                mount_dev(&dev)?;
                let _ = run("btrfs", &["filesystem", "resize", "max", MNT]);
            }
            return Err(e);
        }
    } else if reencrypt_pending(&dev) {
        say("Finishing the lock on the stick…");
        run_stdin_at(
            Some(reencrypt_dir()?),
            "cryptsetup",
            &[
                "reencrypt",
                "--resume-only",
                NO_TOKENS,
                "--key-file=-",
                "--batch-mode",
                &dev,
            ],
            password,
        )?;
    }
    if !Path::new(&format!("/dev/mapper/{MAPPER}")).exists() {
        if is_open() {
            run("umount", &[MNT])?;
        }
        run_stdin(
            "cryptsetup",
            &["open", NO_TOKENS, "--key-file=-", &dev, MAPPER],
            password,
        )?;
    }
    if !is_open() {
        mount()?;
    }
    run("btrfs", &["filesystem", "resize", "max", MNT])?;
    // The encrypted level from now on: the plain level's secrets go.
    change_config(&config_path(), |t| {
        t.remove("protection");
        t.insert("tpm".into(), false.into());
    })?;
    clear_plain_cache();
    let _ = fs::remove_file(console_hash_path());
    let _ = fs::remove_file(phone_password_path());
    // The TPM slot comes only when everything is done (alpd), so a cut-off
    // run always asks for the password and resumes (storage review).
    let _ = say;
    Ok(())
}

/// Unprotected (ADR 0016 levels 1 and 2): plain index and archive.
pub fn plain() -> bool {
    matches!(protection(), "none" | "console")
}

/// The console password of level 2, as `openssl passwd -6` (SHA-512 crypt)
/// keeps it, inside the (plain) index.
fn console_hash_path() -> PathBuf {
    path("alp/console.hash")
}

/// Level 1 (no password, ADR 0016): phones still sign in to Immich with a
/// password. A random one is made at setup and shown on the phone screen.
fn phone_password_path() -> PathBuf {
    path("alp/phone-password")
}

/// The phone password of an unprotected stick without a password.
pub fn phone_password() -> Option<String> {
    (protection() == "none")
        .then(|| fs::read_to_string(phone_password_path()).ok())
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 12 letters and digits that are easy to type on a phone (no 0/o, 1/l).
pub fn easy_password(random: &[u8]) -> String {
    const A: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    random
        .iter()
        .take(12)
        .map(|b| A[*b as usize % A.len()] as char)
        .collect()
}

/// SHA-512 crypt of `password` with `salt` (`openssl passwd -6`; the
/// password on stdin only).
pub(crate) fn crypt(password: &str, salt: Option<&str>) -> Result<String, String> {
    // openssl's sha512-crypt has no rounds option: the standard's 5000
    // rounds. It guards the console of an unencrypted stick, not data.
    let mut args = vec!["passwd", "-6", "-stdin"];
    if let Some(s) = salt {
        args.extend(["-salt", s]);
    }
    run_stdin("openssl", &args, &format!("{password}\n"))
}

/// The salt of a `$6$salt$hash` line.
pub fn crypt_salt(hash: &str) -> Option<&str> {
    let mut f = hash.strip_prefix("$6$")?.split('$');
    let salt = f.next()?;
    f.next()?;
    Some(salt).filter(|s| !s.is_empty())
}

/// This computer has a TPM 2.0 chip the kernel can use.
pub fn tpm_present() -> bool {
    fs::read_to_string("/sys/class/tpm/tpm0/tpm_version_major").is_ok_and(|v| v.trim() == "2")
}

/// Always `none`: ALP-OS does not use a security chip (owner decision
/// 2026-12-12, reverses the 2026-10-19 TPM2 auto-unlock). The password (or
/// the recovery words) is typed at every start of an encrypted archive. The
/// function stays so older alpd answers and clients keep their shape.
pub fn tpm_state() -> &'static str {
    "none"
}

/// Remove a TPM key slot an earlier version sealed (`password` unlocks the
/// volume for systemd-cryptenroll and goes to its stdin only).
fn tpm_wipe(dev: &str, password: &str) -> Result<(), String> {
    run_stdin(
        "systemd-cryptenroll",
        &["--wipe-slot=tpm2", "--unlock-key-file=/dev/stdin", dev],
        password,
    )
    .map(drop)
}

/// After the password opened the index: forget any TPM key slot an earlier
/// version made, so a stolen computer cannot open the archive by itself.
/// Never seals a new one. Never fails the unlock.
pub fn tpm_refresh(password: &str) {
    if plain() {
        return;
    }
    let _ = set_config("tpm", false.into());
    let _ = set_config("tpm_disabled", true.into());
    if !tpm_present() {
        return;
    }
    let Ok((name, _)) = index_partition() else {
        return;
    };
    if let Err(e) = tpm_wipe(&format!("/dev/{name}"), password) {
        eprintln!("ALP-OS Live: old TPM slot not removed: {e}");
    }
}

fn settings_path() -> PathBuf {
    path("settings.toml")
}

/// Serious encryption chosen for this stick's archive (owner decision
/// 2026-10-24 item 4, ADR 0013)? Read inside the open index.
pub fn serious() -> bool {
    fs::read_to_string(settings_path())
        .ok()
        .and_then(|s| s.parse::<toml::Table>().ok())
        .and_then(|t| t.get("serious")?.as_bool())
        == Some(true)
}

/// Turn on serious encryption: remember it inside the index, then remove
/// the TPM key slot of the index (`systemd-cryptenroll --wipe-slot=tpm2`,
/// unlocked with `password` on stdin), so the password is typed at every
/// start. The caller checked the password. Fails (and the archive is not
/// made) when the slot cannot be removed.
pub fn set_serious(password: &str) -> Result<(), Fail> {
    let failed = |e: String| {
        Fail::new(
            "index.failed",
            format!("ALPArchive could not turn off automatic unlocking: {e}."),
        )
    };
    if !is_open() {
        return Err(Fail::new("locked", "Type your ALP-OS Password first."));
    }
    let mut t = toml::Table::new();
    t.insert("serious".into(), true.into());
    write_atomic(&settings_path(), &t.to_string()).map_err(failed)?;
    set_config("tpm", false.into()).map_err(failed)?;
    set_config("tpm_disabled", true.into()).map_err(failed)?;
    if !plain() {
        let (name, _) = index_partition().map_err(failed)?;
        restart_key_remove(&format!("/dev/{name}"), password).map_err(failed)?;
    }
    if tpm_present() {
        let (name, _) = index_partition().map_err(failed)?;
        run_stdin(
            "systemd-cryptenroll",
            &[
                "--wipe-slot=tpm2",
                "--unlock-key-file=/dev/stdin",
                &format!("/dev/{name}"),
            ],
            password,
        )
        .map_err(failed)?;
    }
    Ok(())
}

const TPM_DEVICE: &str = "/dev/tpmrm0";
const TPM_WAIT_SECS: u64 = 30;

/// Wait up to `secs` seconds for `path` to exist.
fn wait_for(path: &str, secs: u64) -> bool {
    for _ in 0..secs * 4 {
        if Path::new(path).exists() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Path::new(path).exists()
}

/// At start: open the index with the TPM chip, if it has a slot for it.
/// `Ok(false)`: nothing to try (no chip, no slot, already open).
pub fn tpm_unlock() -> Result<bool, String> {
    if encrypting() {
        return Ok(false);
    }
    if !is_open() && configured().is_some() && plain() {
        // Unprotected: nothing to unlock, the plain index opens at start.
        let (name, _) = index_partition()?;
        mount_dev(&format!("/dev/{name}"))?;
        return Ok(true);
    }
    if is_open() || tpm_state() != "on" {
        return Ok(false);
    }
    // alpd can start before the kernel's TPM resource manager is there
    // (/sys/class/tpm/tpm0 shows up first). Unsealing then fails, and the
    // chip must not be marked as refusing because of that.
    if !wait_for(TPM_DEVICE, TPM_WAIT_SECS) {
        return Err(format!(
            "{TPM_DEVICE} did not appear within {TPM_WAIT_SECS} s"
        ));
    }
    let (name, _) = index_partition()?;
    let dev = format!("/dev/{name}");
    if !Path::new(&format!("/dev/mapper/{MAPPER}")).exists()
        && let Err(e) = run(
            "cryptsetup",
            &[
                "open",
                "--token-only",
                "--token-type",
                "systemd-tpm2",
                &dev,
                MAPPER,
            ],
        )
    {
        // Remember it, so the screen asks for the password and the next
        // password unlock seals a new slot.
        let _ = set_config("tpm", false.into());
        return Err(e);
    }
    mount()?;
    Ok(true)
}

/// Is `password` the index password? (cryptsetup tries the key slots;
/// nothing is opened.) Used by the console sign-in and delete checks.
pub fn check(password: &str) -> Result<(), Fail> {
    match protection() {
        // No password: every check passes (the user chose it, ADR 0016).
        "none" => return Ok(()),
        "console" => {
            let wrong = || {
                Fail::new(
                    "password.wrong",
                    "That is not the password of this ALPArchive. Please try again.",
                )
            };
            let want = fs::read_to_string(console_hash_path()).map_err(|e| {
                Fail::new(
                    "index.failed",
                    format!("The console password is missing: {e}."),
                )
            })?;
            let want = want.trim();
            // One line only: openssl reads up to the first newline.
            check_password(password).map_err(|_| wrong())?;
            let salt = crypt_salt(want).ok_or_else(wrong)?;
            let got = crypt(password, Some(salt)).map_err(|e| Fail::new("index.failed", e))?;
            return if got.trim() == want {
                Ok(())
            } else {
                Err(wrong())
            };
        }
        _ => {}
    }
    let (name, _) = index_partition().map_err(|e| {
        Fail::new(
            "index.missing",
            format!("No password was chosen on this stick yet: {e}."),
        )
    })?;
    run_stdin(
        "cryptsetup",
        &[
            "open",
            "--test-passphrase",
            NO_TOKENS,
            "--key-file=-",
            &format!("/dev/{name}"),
        ],
        password,
    )
    .map(drop)
    .map_err(|e| wrong_or(e, "index.failed"))
}

fn wrong_or(e: String, key: &'static str) -> Fail {
    if e.contains("(exit status: 2)") {
        // cryptsetup: exit code 2 = no key available with this passphrase.
        Fail::new(
            "password.wrong",
            "That is not the password of this ALPArchive. Please try again.",
        )
    } else {
        Fail::new(key, format!("The index could not be opened: {e}."))
    }
}

pub fn is_open() -> bool {
    crate::mountinfo().is_ok_and(|m| m.lines().any(|l| l.split_whitespace().nth(4) == Some(MNT)))
}

/// `setup` (no password chosen yet), `locked` or `open`.
pub fn lock_state() -> &'static str {
    if is_open() {
        "open"
    } else if configured().is_some() {
        "locked"
    } else {
        "setup"
    }
}

/// A stick partition: kernel name, PARTUUID, type UUID.
pub(crate) type StickPart = (String, String, String);

/// The stick (system disk) and its partitions.
pub(crate) fn stick() -> Result<(String, Vec<StickPart>), String> {
    let r = inspect::inspect(&inspect::Roots::system());
    // The disk ALP-OS runs from, or the installed disk in the setup v3
    // helper (crate::target, ADR 0034).
    let d = crate::target::system_disk(&r.disks).ok_or("the ALP-OS stick was not found")?;
    Ok((
        d.id.0.clone(),
        d.partitions
            .iter()
            .map(|p| {
                (
                    p.name.clone(),
                    p.partition_uuid.clone(),
                    p.type_uuid.clone(),
                )
            })
            .collect(),
    ))
}

fn index_partition() -> Result<(String, String), String> {
    let want = configured().ok_or("no index set up")?;
    let (_, parts) = stick()?;
    parts
        .into_iter()
        .find(|(_, uuid, _)| uuid.eq_ignore_ascii_case(&want))
        .map(|(name, uuid, _)| (name, uuid))
        .ok_or_else(|| "the index partition is not on this stick".into())
}

/// First start: add the index partition on the stick, encrypt it with
/// `password`, make the filesystem, open it. `say` gets progress text.
pub fn setup(password: &str, say: &mut dyn FnMut(&str)) -> Result<(), Fail> {
    check_password(password)?;
    let (name, partuuid) = new_partition(say)?;
    let internal = |e: String| {
        Fail::new(
            "index.failed",
            format!("The stick could not be prepared: {e}."),
        )
    };
    let dev = format!("/dev/{name}");
    say("Locking it with your password…");
    run_stdin(
        "cryptsetup",
        &[
            "luksFormat",
            "--batch-mode",
            "--type",
            "luks2",
            "--pbkdf",
            "argon2id",
            "--pbkdf-memory",
            PBKDF_MEMORY_KIB,
            "--key-file=-",
            &dev,
        ],
        password,
    )
    .map_err(internal)?;
    run_stdin(
        "cryptsetup",
        &["open", NO_TOKENS, "--key-file=-", &dev, MAPPER],
        password,
    )
    .map_err(internal)?;
    say("Preparing the index…");
    let mapped = format!("/dev/mapper/{MAPPER}");
    run("mkfs.btrfs", &["--quiet", "-L", LABEL, &mapped]).map_err(internal)?;
    mount().map_err(internal)?;
    let mut t = toml::Table::new();
    t.insert("partuuid".into(), partuuid.into());
    t.insert("mount".into(), MNT.into());
    t.insert("tpm".into(), false.into());
    write_atomic(&config_path(), &t.to_string()).map_err(internal)?;
    forget_setup();
    if tpm_present() {
        // tpm_refresh only removes an old chip slot (ADR 0038); the 0.2.92
        // laptop log showed the old words, which said the opposite.
        say("Making sure only your password opens it…");
        tpm_refresh(password);
    }
    Ok(())
}

/// First start, unprotected (ADR 0016 levels 1 and 2): the same partition,
/// plain Btrfs, no encryption. `password` (level 2) guards the console only
/// and is kept as a hash in the index. The caller showed the warning.
pub fn setup_plain(password: Option<&str>, say: &mut dyn FnMut(&str)) -> Result<(), Fail> {
    if let Some(pw) = password {
        check_password(pw)?;
    }
    let (name, partuuid) = new_partition(say)?;
    say("Preparing the index…");
    let res = plain_format(&format!("/dev/{name}"), &partuuid, password);
    if res.is_err() && is_open() {
        // So a second try can format it again.
        let _ = run("umount", &[MNT]);
    }
    clear_plain_cache();
    res.map_err(|e| {
        Fail::new(
            "index.failed",
            format!("The stick could not be prepared: {e}."),
        )
    })
}

fn plain_format(dev: &str, partuuid: &str, password: Option<&str>) -> Result<(), String> {
    // A partition left from an earlier encrypted setup: its old header goes.
    let _ = run("wipefs", &["--all", "--quiet", dev]);
    run("mkfs.btrfs", &["--quiet", "--force", "-L", LABEL, dev])?;
    mount_dev(dev)?;
    if let Some(pw) = password {
        let h = crypt(pw, None)?;
        write_atomic(&console_hash_path(), &format!("{}\n", h.trim()))?;
    } else {
        let mut r = [0u8; 12];
        fs::File::open("/dev/urandom")
            .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut r))
            .map_err(|e| e.to_string())?;
        write_atomic(&phone_password_path(), &format!("{}\n", easy_password(&r)))?;
    }
    let mut t = toml::Table::new();
    t.insert("partuuid".into(), partuuid.into());
    t.insert("mount".into(), MNT.into());
    t.insert("tpm".into(), false.into());
    let level = if password.is_some() {
        "console"
    } else {
        "none"
    };
    t.insert("protection".into(), level.into());
    write_atomic(&config_path(), &t.to_string())?;
    forget_setup();
    Ok(())
}

/// The index partition for a first start: made by systemd-repart in the
/// stick's free space, or the one left by an earlier setup. Kernel name and
/// PARTUUID.
fn new_partition(say: &mut dyn FnMut(&str)) -> Result<(String, String), Fail> {
    let internal = |e: String| {
        Fail::new(
            "index.failed",
            format!("The stick could not be prepared: {e}."),
        )
    };
    crate::archive::state_ready().map_err(|e| Fail::new("state.not_ready", e))?;
    if configured().is_some() {
        return Err(Fail::new(
            "index.exists",
            "A password was already chosen on this stick.",
        ));
    }
    if let Some((uuid, mode)) = wipe_pending() {
        // A reset was cut off: finish erasing the old index first.
        say("Finishing erasing the stick…");
        finish_wipe(&uuid, mode, &mut |done, total, _| {
            say(&format!(
                "Finishing erasing the stick… {}%",
                done.saturating_mul(100) / total.max(1)
            ))
        })
        .map_err(internal)?;
    }
    say("Making room on the stick…");
    let (disk, before) = stick().map_err(internal)?;
    // Only the boot stick is ever passed to systemd-repart.
    let existing = before
        .iter()
        .find(|(_, _, t)| t.eq_ignore_ascii_case(TYPE_UUID))
        .cloned();
    let existing_was_found = existing.is_some();
    let part = match existing {
        Some(p) => p,
        None => {
            run(
                "systemd-repart",
                &[
                    "--dry-run=no",
                    "--no-pager",
                    &format!("--definitions={}", repart_dir(disk_bytes(&disk))),
                    &format!("/dev/{disk}"),
                ],
            )
            .map_err(internal)?;
            let _ = run("udevadm", &["settle", "--timeout=30"]);
            stick()
                .map_err(internal)?
                .1
                .into_iter()
                .find(|(_, _, t)| t.eq_ignore_ascii_case(TYPE_UUID))
                .ok_or_else(|| internal("the new partition did not appear".into()))?
        }
    };
    let (name, partuuid, _) = part;
    if existing_was_found {
        let h = holds(&format!("/dev/{name}"));
        let began = setup_began_on(fs::read_to_string(setup_marker()), &partuuid);
        if !reuse_allowed(began, wipe_pending().is_some(), h) {
            eprintln!(
                "alpd: the index partition holds a volume but no config names it ({h:?}); not formatting it"
            );
            return Err(Fail::new(
                "index.exists",
                "This stick already holds an archive index, but its settings file is missing. Nothing was erased.",
            ));
        }
    }
    // From here the partition may be formatted: a retry after a power cut
    // must be allowed to go on.
    write_atomic(&setup_marker(), &format!("{partuuid}\n")).map_err(internal)?;
    Ok((name, partuuid))
}

fn mount() -> Result<(), String> {
    mount_dev(&format!("/dev/mapper/{MAPPER}"))
}

/// How much written data may wait in memory for the index's disk, in bytes.
const MAX_UNWRITTEN: u64 = 16 << 20;

/// Let at most [`MAX_UNWRITTEN`] wait for the disk of the index on `dev`
/// (`sys` is `/sys/fs/btrfs`). By default Linux lets a fifth of the memory
/// wait, and a small save that must be on the disk (fsync) waits behind all
/// of it: while the photo service was unpacked onto a USB stick, the recovery
/// words took about 5 minutes (0.2.95 laptop test; ADR 0015 addendum
/// 2026-12-23). The stick is not slower for it.
fn limit_unwritten(sys: &Path, dev: &str) -> Result<(), String> {
    let dev = fs::canonicalize(dev).map_err(|e| format!("{dev}: {e}"))?;
    let name = dev.file_name().unwrap_or_default();
    let bdi = fs::read_dir(sys)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|f| f.path())
        .find(|f| f.join("devices").join(name).exists())
        .ok_or("the kernel does not list its file system")?
        .join("bdi");
    let set = |file: &str, v: String| {
        fs::write(bdi.join(file), v).map_err(|e| format!("{file} not set: {e}"))
    };
    // Without strict_limit the limit counts only once much waits everywhere.
    set("strict_limit", "1".into())?;
    set("max_bytes", MAX_UNWRITTEN.to_string())
}

/// Gives `at` this mode, only when it has another: a full or read-only disk
/// refuses even a change to the same one.
pub(crate) fn mode_is(at: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if fs::metadata(at)?.permissions().mode() & 0o7777 == mode {
        return Ok(());
    }
    fs::set_permissions(at, fs::Permissions::from_mode(mode))
}

/// Mount the index filesystem on `dev` (the opened LUKS volume, or the plain
/// partition of an unprotected stick) and make its folders.
fn mount_dev(dev: &str) -> Result<(), String> {
    fs::create_dir_all(MNT).map_err(|e| e.to_string())?;
    run(
        "mount",
        &[
            "-t",
            "btrfs",
            "-o",
            "compress=zstd:3,noatime,nosuid,nodev",
            dev,
            MNT,
        ],
    )?;
    if let Err(e) = limit_unwritten(Path::new("/sys/fs/btrfs"), dev) {
        eprintln!("alp-live: saves to the index can be slow: {e}");
    }
    let ready = ["keys", "immich", "alp"]
        .iter()
        .try_for_each(|d| fs::create_dir_all(path(d)))
        .and_then(|()| mode_is(Path::new(&path("keys")), 0o700));
    ready.map_err(|e| {
        // Mounted means ready for everybody else: so not left half ready.
        match run("umount", &[MNT]) {
            Ok(_) => e.to_string(),
            Err(u) => format!("{e}; and {u}"),
        }
    })
}

/// Unlock with the password. A wrong password is `password.wrong`.
pub fn unlock(password: &str) -> Result<(), Fail> {
    if encrypting() {
        return Err(Fail::new(
            "encrypt.running",
            "ALPArchive is being encrypted. Please wait until it is done.",
        ));
    }
    if plain() {
        // Unprotected: open (normally done at start) and check the console
        // password.
        if !is_open() {
            tpm_unlock().map_err(|e| {
                Fail::new(
                    "index.failed",
                    format!("The index could not be opened: {e}."),
                )
            })?;
        }
        return check(password);
    }
    let open = is_open();
    let (dev, resume) = if open {
        (String::new(), false)
    } else {
        let (name, _) = index_partition()
            .map_err(|e| Fail::new("index.missing", format!("The index was not found: {e}.")))?;
        let dev = format!("/dev/{name}");
        let resume = reencrypt_pending(&dev);
        (dev, resume)
    };
    let mapped = Path::new(&format!("/dev/mapper/{MAPPER}")).exists();
    for step in unlock_steps(open, mapped, resume) {
        match step {
            // Already open or mapped (another start opened it, or a
            // planned restart's one-time key): the password is still checked
            // (crypto review 2026-12-22: never Ok without it).
            UnlockStep::Check => check(password)?,
            // Encrypt later was cut off (ADR 0018): finish it first.
            UnlockStep::Resume => run_stdin_at(
                Some(reencrypt_dir().map_err(|e| Fail::new("index.failed", e))?),
                "cryptsetup",
                &[
                    "reencrypt",
                    "--resume-only",
                    NO_TOKENS,
                    "--key-file=-",
                    "--batch-mode",
                    &dev,
                ],
                password,
            )
            .map(drop)
            .map_err(|e| wrong_or(e, "index.failed"))?,
            UnlockStep::Open => run_stdin(
                "cryptsetup",
                &["open", NO_TOKENS, "--key-file=-", &dev, MAPPER],
                password,
            )
            .map(drop)
            .map_err(|e| wrong_or(e, "index.failed"))?,
            UnlockStep::Mount => mount().map_err(|e| {
                Fail::new(
                    "index.failed",
                    format!("The index could not be opened: {e}."),
                )
            })?,
        }
    }
    Ok(())
}

/// A step of [`unlock`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnlockStep {
    /// `cryptsetup open --test-passphrase` with the password.
    Check,
    /// Finish a cut-off "Encrypt later" with the password.
    Resume,
    /// `cryptsetup open` with the password.
    Open,
    Mount,
}

/// What [`unlock`] does for an encrypted index: every way checks the
/// password (an open or check) before it answers yes.
fn unlock_steps(open: bool, mapped: bool, resume: bool) -> Vec<UnlockStep> {
    use UnlockStep::*;
    if open {
        return vec![Check];
    }
    let mut v = Vec::new();
    if resume {
        v.push(Resume);
    }
    v.push(if mapped { Check } else { Open });
    v.push(Mount);
    v
}

/// Close the index (after Immich and the archive).
pub fn close() -> Result<(), String> {
    if is_open() {
        run("umount", &[MNT])?;
    }
    if Path::new(&format!("/dev/mapper/{MAPPER}")).exists() {
        run("cryptsetup", &["close", MAPPER])?;
    }
    Ok(())
}

/// "Delete everything and start over" (owner 2026-10-24): close the index,
/// make it permanently unreadable with `cryptsetup erase` (every key slot,
/// the TPM slot too, is destroyed; the gallery data, family account, keys
/// and chain words inside are gone) and forget it, so the stick is back at
/// first start (`lock.state = setup`). The partition stays and is reused by
/// the next `setup`. Only the configured index partition of this stick is
/// touched; without one, nothing is done.
///
/// `mode`: how an index without a password is erased (ADR 0097). Safe
/// delete of the archive writes over all of it, which takes long on a big
/// stick; every other way empties it at once.
pub fn reset(mode: crate::wipe::Mode, progress: crate::wipe::Progress) -> Result<String, String> {
    let Some(_) = configured() else {
        return Ok("no index was set up".into());
    };
    let was_plain = plain();
    // The words' check goes first (ADR 0054); the erase destroys it anyway.
    if let Err(e) = words_check_remove() {
        eprintln!("ALP-OS Live: reset: the words' check stays until the erase: {e}");
    }
    close()?;
    let (name, partuuid) = index_partition()?;
    let how = if was_plain {
        // Unprotected: the gallery database and thumbnails are plain on the
        // partition, so it is erased here and not only forgotten. The
        // marker comes first and the config goes before the wipe: a
        // power cut then lands at setup, which finishes the wipe before it
        // formats anything (`new_partition`). The marker holds the PARTUUID,
        // not the kernel name, which can change between boots (review W1).
        // A failure, or only a partial overwrite, is reported and the marker
        // stays, so the next setup tries again (review W2).
        write_atomic(&wipe_marker(), &wipe_note(&partuuid, mode))?;
        // The marker says how from here on.
        ask_safe(false)?;
        fs::remove_file(config_path()).map_err(|e| e.to_string())?;
        clear_plain_cache();
        // Really gone before the wipe: a config that came back after a
        // power cut would hide that the wipe is not finished (K037-05).
        sync_state_dir()?;
        finish_wipe(&partuuid, mode, progress)?
            .describe()
            .to_string()
    } else {
        // Same order as above (owner's 0.2.89 report, review B1): the
        // config must never outlive the key slots, or the next start asks
        // for a password that opens nothing and Delete everything cannot
        // run again. So the marker first, then the config goes (synced),
        // then the key slots. A power cut or a failed erase from here on
        // lands at setup, which overwrites the whole partition before it
        // formats anything (`new_partition`).
        write_atomic(&wipe_marker(), &format!("{partuuid}\n"))?;
        ask_safe(false)?;
        fs::remove_file(config_path()).map_err(|e| e.to_string())?;
        clear_plain_cache();
        sync_state_dir()?;
        run(
            "cryptsetup",
            &["erase", "--batch-mode", &format!("/dev/{name}")],
        )?;
        // Then the header itself (T-LIVE-04 checks `cryptsetup isLuks`
        // fails). A failure here must not leave a half-reset stick (review
        // F2): the key slots are gone already, so log it and go on.
        if let Err(e) = run("wipefs", &["--all", "--quiet", &format!("/dev/{name}")]) {
            eprintln!("ALP-OS Live: reset: the index header stays (no key slots): {e}");
        }
        // Every key slot is gone: nothing is left to overwrite.
        fs::remove_file(wipe_marker()).map_err(|e| e.to_string())?;
        "encrypted: every key slot destroyed".to_string()
    };
    sync_state_dir()?;
    Ok(how)
}

fn sync_state_dir() -> Result<(), String> {
    let dir = config_path();
    fs::File::open(dir.parent().unwrap_or(Path::new("/")))
        .and_then(|d| d.sync_all())
        .map_err(|e| e.to_string())
}

/// Set while an unprotected index is being overwritten (it holds the
/// partition's PARTUUID); removed when the wipe is done.
fn wipe_marker() -> PathBuf {
    Path::new(STATE_DIR).join("live/index-wipe-pending")
}

/// There while a safe delete of the archive has not come to the index yet.
fn safe_asked_path() -> PathBuf {
    Path::new(STATE_DIR).join("live/safe-delete-asked")
}

/// Keep (or forget) that the person asked for a safe delete. When it stops
/// after the archive's disks, the next try finds no archive to ask about,
/// and the index is still erased the way they chose.
pub fn ask_safe(safe: bool) -> Result<(), String> {
    if safe {
        return write_atomic(&safe_asked_path(), "safe\n");
    }
    match fs::remove_file(safe_asked_path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Did a safe delete stop before it came to the index?
pub fn safe_asked() -> bool {
    safe_asked_path().exists()
}

/// Written before a first setup touches the index partition, removed once
/// the config says it is set up. A cut-off setup leaves it, so the retry may
/// start again; without it, a partition that still holds a volume is not
/// formatted (audit 0.2.89, review M3).
fn setup_marker() -> PathBuf {
    Path::new(STATE_DIR).join("live/index-setup-started")
}

/// The setup is done and its config is on the stick: from now on nothing may
/// format the partition because of the marker.
fn forget_setup() {
    match fs::remove_file(setup_marker()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            eprintln!("ALP-OS Live: the note of the first setup stays: {e}");
        }
        _ => {
            let _ = sync_state_dir();
        }
    }
}

/// Did a setup that was cut off begin on this very partition? A marker about
/// another one says nothing about it (K037-02).
fn setup_began_on(marker: std::io::Result<String>, partuuid: &str) -> bool {
    !partuuid.is_empty() && marker.is_ok_and(|m| m.trim().eq_ignore_ascii_case(partuuid))
}

/// What the index partition holds, as far as reusing it is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holds {
    /// Nothing: no signature, or an encrypted volume with every key slot gone.
    Nothing,
    /// A filesystem or an encrypted volume that can still be opened.
    Volume,
    /// It could not be read: treated like a volume.
    Unknown,
}

/// May a first setup format the partition it found? Pure. A cut-off setup
/// (marker), a wipe still to finish, or an empty partition: yes. Anything
/// that still holds a volume while the config that names it is missing:
/// no, the config may only be lost.
fn reuse_allowed(marker: bool, wipe_pending: bool, holds: Holds) -> bool {
    marker || wipe_pending || holds == Holds::Nothing
}

/// Active key slots in `cryptsetup luksDump` text (LUKS2 `  0: luks2` lines
/// under "Keyslots:"). `None`: the text has no such part, so it is not the
/// listing this knows, and nothing follows from it (K037-03).
fn luks_active_slots(dump: &str) -> Option<usize> {
    let mut in_slots = false;
    let mut n = 0;
    dump.lines().find(|l| l.starts_with("Keyslots:"))?;
    for l in dump.lines() {
        if l.starts_with("Keyslots:") {
            in_slots = true;
        } else if l.chars().next().is_some_and(|c| !c.is_whitespace()) {
            in_slots = false;
        } else if in_slots {
            let t = l.trim_start();
            let (num, rest) = t.split_once(':').unwrap_or(("", ""));
            if l.starts_with("  ")
                && !l.starts_with("   ")
                && !num.is_empty()
                && num.bytes().all(|b| b.is_ascii_digit())
                && rest.trim_start().starts_with("luks")
            {
                n += 1;
            }
        }
    }
    Some(n)
}

fn holds(dev: &str) -> Holds {
    match Command::new("blkid")
        .args(["-p", "-s", "TYPE", "-o", "value", dev])
        .output()
    {
        // blkid -p on an empty partition exits 0 with no TYPE, or 2.
        Ok(o) if o.status.success() || o.status.code() == Some(2) => {
            let t = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if t.is_empty() {
                Holds::Nothing
            } else if t == "crypto_LUKS" {
                match run("cryptsetup", &["luksDump", dev]) {
                    Ok(d) => match luks_active_slots(&d) {
                        Some(0) => Holds::Nothing,
                        Some(_) => Holds::Volume,
                        None => Holds::Unknown,
                    },
                    Err(_) => Holds::Unknown,
                }
            } else {
                Holds::Volume
            }
        }
        _ => Holds::Unknown,
    }
}

/// A wipe cut off by a power cut (or only partly done), still to finish:
/// the PARTUUID of the partition, and how it is erased.
pub fn wipe_pending() -> Option<(String, crate::wipe::Mode)> {
    parse_wipe_note(&fs::read_to_string(wipe_marker()).ok()?)
}

/// The marker's text (pure): the PARTUUID, and a second line `quick` when
/// nothing has to be written over.
fn wipe_note(partuuid: &str, mode: crate::wipe::Mode) -> String {
    match mode {
        crate::wipe::Mode::Quick => format!("{partuuid}\nquick\n"),
        crate::wipe::Mode::Secure => format!("{partuuid}\n"),
    }
}

/// [`wipe_note`] read back (pure). Without that second line, or with
/// anything else in it, it is the safe way.
fn parse_wipe_note(text: &str) -> Option<(String, crate::wipe::Mode)> {
    let mut lines = text.lines().map(str::trim);
    let uuid = lines.next().filter(|u| !u.is_empty())?;
    let mode = match lines.next() {
        Some("quick") => crate::wipe::Mode::Quick,
        _ => crate::wipe::Mode::Secure,
    };
    Some((uuid.to_string(), mode))
}

/// The kernel name of this stick's index partition with PARTUUID `uuid`,
/// found by PARTUUID and GPT type, never by a stored kernel name.
fn index_part_by_uuid(parts: &[StickPart], uuid: &str) -> Option<String> {
    parts
        .iter()
        .find(|(_, u, t)| u.eq_ignore_ascii_case(uuid) && t.eq_ignore_ascii_case(TYPE_UUID))
        .map(|(n, _, _)| n.clone())
}

/// Erase the index partition with PARTUUID `uuid`, then forget the marker.
/// Only ever the stick's own index partition: it is looked up on the stick
/// by PARTUUID and its GPT type checked again. Of the safe way only a full
/// overwrite counts: after a partial one (edges only) the marker stays and
/// an error is returned.
fn finish_wipe(
    uuid: &str,
    mode: crate::wipe::Mode,
    progress: crate::wipe::Progress,
) -> Result<crate::wipe::Method, String> {
    // The config is gone by now: check by the stick's own partition type.
    let (_, parts) = stick()?;
    let name = index_part_by_uuid(&parts, uuid).ok_or_else(|| {
        format!("the partition to erase ({uuid}) is not this stick's index partition")
    })?;
    let m = crate::wipe::wipe(Path::new(&format!("/dev/{name}")), mode, progress)?;
    if !m.complete() {
        return Err(format!(
            "the stick was only partly erased ({}); it will be tried again at the next start",
            m.describe()
        ));
    }
    fs::remove_file(wipe_marker()).map_err(|e| e.to_string())?;
    sync_state_dir()?;
    Ok(m)
}

/// Bytes a safe delete writes over on the stick: an index without a
/// password. An encrypted one only loses its keys.
pub fn overwrite_bytes() -> u64 {
    if !plain() {
        return 0;
    }
    index_partition()
        .and_then(|(name, _)| crate::wipe::size_of(&Path::new("/dev").join(name)))
        .unwrap_or(0)
}

/// Size and free bytes of a mounted filesystem (`df`).
pub fn usage(at: &str) -> Option<(u64, u64)> {
    let s = run("df", &["-B1", "--output=size,avail", at]).ok()?;
    let l = s.lines().last()?.to_string();
    // What is not a number is not known, never a full disk.
    let mut it = l.split_whitespace().map(|v| v.parse::<u64>().ok());
    Some((it.next()??, it.next()??))
}

/// Room that stays free: with less, no new photos are taken. 2 %, at
/// least 512 MiB.
pub fn reserve(size: u64) -> u64 {
    (size / 50).max(512 << 20)
}

/// Space level for warnings (owner: the index must never run full):
/// `ok`, `low` (below `low_percent`) or `full` (below the reserve, where
/// uploads are refused).
pub fn space_level(size: u64, free: u64, low_percent: u64) -> &'static str {
    let reserve = reserve(size);
    if free < reserve {
        "full"
    } else if free.saturating_mul(100) < size.saturating_mul(low_percent) {
        "low"
    } else {
        "ok"
    }
}

// ------------------------------------------------ planned restart (ADR 0053)

/// How long an armed one-time unlock may wait for its restart.
pub const RESTART_MAX_AGE_SECS: u64 = alp_storage::restart_unlock::MAX_AGE_SECS;
/// What [`restart_unlock_at_start`] found.
pub use alp_storage::restart_unlock::Taken as RestartTaken;

/// The restart slot's key, inside the index (never outside it).
const RESTART_KEY_REL: &str = "keys/restart.key";
/// One restart-unlock step at a time (made, armed, used, removed).
static RESTART: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn restart_lock() -> std::sync::MutexGuard<'static, ()> {
    RESTART.lock().unwrap_or_else(|e| e.into_inner())
}

/// The one-time ticket on the plain state partition (0600, root).
fn restart_ticket() -> PathBuf {
    Path::new(STATE_DIR).join("live/restart-unlock")
}

fn restart_clock() -> alp_storage::restart_unlock::Clock {
    alp_storage::restart_unlock::Clock {
        boot: fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .map(|b| b.trim().to_string())
            .unwrap_or_default(),
        secs: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    }
}

fn restart_key() -> Option<alp_crypto::keys::UnlockKey> {
    let text = zeroize::Zeroizing::new(fs::read_to_string(path(RESTART_KEY_REL)).ok()?);
    alp_crypto::keys::UnlockKey::from_hex(&text).ok()
}

/// Nothing to do for a planned restart here: no encrypted index, or one
/// that is being encrypted, or serious encryption (password every start).
fn restart_unsupported() -> bool {
    configured().is_none() || plain() || encrypting() || encrypt_step().is_some()
}

/// After the typed password opened the index (sign-in, setup, unlock):
/// make the restart slot once (ADR 0053), and remove a one-time slot no
/// ticket claims. `Ok(true)`: the slot was made now. Never logs a secret.
pub fn restart_key_ensure(password: &str) -> Result<bool, String> {
    let _one = restart_lock();
    if restart_unsupported() || !is_open() || serious() {
        return Ok(false);
    }
    let (name, _) = index_partition()?;
    let dev = format!("/dev/{name}");
    let mut sys = alp_storage::pool::System;
    if let Err(e) = alp_storage::restart_unlock::clear_orphan(&mut sys, &dev, &restart_ticket()) {
        eprintln!("ALP-OS Live: restart unlock: {}", e.detail);
    }
    // Slot 30 is checked before the kept key is ever replaced; one that
    // holds another key is removed first, the password being the proof.
    let stored = restart_key();
    alp_storage::restart_unlock::ensure_auth(
        &mut sys,
        &dev,
        password,
        stored.as_ref(),
        &mut |key| {
            // 64 bytes, allocated once (never moved, see restart_unlock).
            let mut text =
                zeroize::Zeroizing::new(Vec::with_capacity(alp_crypto::keys::UNLOCK_KEY_HEX));
            key.write_hex(&mut *text).map_err(|e| e.to_string())?;
            let text = std::str::from_utf8(&text).map_err(|e| e.to_string())?;
            write_atomic(&path(RESTART_KEY_REL), text)
        },
    )
    .map_err(|e| e.detail)
}

/// Serious encryption turned on (ADR 0013): the password at every start,
/// so no planned restart may open the index by itself. Slot 30 goes, with
/// the typed password as proof, then the kept key and any armed ticket.
fn restart_key_remove(dev: &str, password: &str) -> Result<(), String> {
    let _one = restart_lock();
    let mut sys = alp_storage::pool::System;
    alp_storage::restart_unlock::disarm(&mut sys, dev, &restart_ticket()).map_err(|e| e.detail)?;
    alp_storage::restart_unlock::remove_auth(&mut sys, dev, password).map_err(|e| e.detail)?;
    match fs::remove_file(path(RESTART_KEY_REL)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Before a planned restart, while the index is still open: the restart
/// slot's key (None: this restart will ask for the password).
pub fn restart_auth() -> Option<alp_crypto::keys::UnlockKey> {
    if restart_unsupported() || !is_open() || serious() {
        return None;
    }
    restart_key()
}

/// The last step of a planned restart: arm the one-time unlock with the
/// key [`restart_auth`] read (the index may be closed by now).
pub fn restart_arm(auth: &alp_crypto::keys::UnlockKey) -> Result<(), String> {
    let _one = restart_lock();
    let (name, _) = index_partition()?;
    alp_storage::restart_unlock::arm(
        &mut alp_storage::pool::System,
        &format!("/dev/{name}"),
        &restart_ticket(),
        auth,
        &restart_clock(),
    )
    .map_err(|e| e.detail)
}

/// Remove an armed one-time unlock (the restart did not happen).
pub fn restart_disarm() -> Result<(), String> {
    let _one = restart_lock();
    let ticket = restart_ticket();
    if !ticket.exists() {
        return Ok(());
    }
    match index_partition() {
        Ok((name, _)) => alp_storage::restart_unlock::disarm(
            &mut alp_storage::pool::System,
            &format!("/dev/{name}"),
            &ticket,
        )
        .map_err(|e| e.detail),
        // No index any more (Start over): only the ticket goes.
        Err(_) => fs::remove_file(&ticket).map_err(|e| e.to_string()),
    }
}

/// A stick may show its partitions some seconds after alpd starts; the
/// ticket is good for one try only, so that try waits for them.
const INDEX_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Asks `f` every `step` until it has an answer, for `wait` at most.
fn until<T>(
    wait: std::time::Duration,
    step: std::time::Duration,
    mut f: impl FnMut() -> Option<T>,
) -> Option<T> {
    let end = std::time::Instant::now() + wait;
    loop {
        if let Some(t) = f() {
            return Some(t);
        }
        if std::time::Instant::now() >= end {
            return None;
        }
        std::thread::sleep(step);
    }
}

/// At start, before the screen asks for the password: open the index once
/// with a planned restart's ticket (ADR 0053). The ticket and the one-time
/// slot are gone afterwards, whether it opened or not.
pub fn restart_unlock_at_start() -> RestartTaken {
    use alp_storage::restart_unlock::{Taken, take};
    let ticket = restart_ticket();
    if !ticket.exists() {
        return Taken::Nothing;
    }
    // The same lock as a password opening (crypto review 2026-12-22): a
    // sign-in waits until the index is open (and then checks its password)
    // or until this gave up. The flag first, so it never sees "busy".
    let _auto = AutoOpening::start();
    let _opening = OPENING.lock().unwrap_or_else(|e| e.into_inner());
    let _one = restart_lock();
    let found = until(INDEX_WAIT, std::time::Duration::from_millis(250), || {
        match index_partition() {
            Ok(found) => Some(Some(found)),
            // None set up: nothing to wait for.
            Err(_) if configured().is_none() => Some(None),
            Err(_) => None,
        }
    });
    let Some((name, _)) = found.flatten() else {
        // No index (Start over, a new stick): the ticket has nothing to open.
        let _ = fs::remove_file(&ticket);
        return Taken::NotUsed("no index to open".into());
    };
    let dev = format!("/dev/{name}");
    let mut sys = alp_storage::pool::System;
    if restart_unsupported()
        || reencrypt_pending(&dev)
        || is_open()
        || Path::new(&format!("/dev/mapper/{MAPPER}")).exists()
    {
        // Not usable now. Same boot and still in time: leave it (the
        // restart may be on its way); otherwise remove it.
        if let Some(left) = alp_storage::restart_unlock::pending(&ticket, &restart_clock()) {
            return Taken::NotYet { left };
        }
        if let Err(e) = alp_storage::restart_unlock::disarm(&mut sys, &dev, &ticket) {
            eprintln!("ALP-OS Live: restart unlock: {}", e.detail);
        }
        return Taken::NotUsed("the index is not waiting for a password".into());
    }
    let o = take(&mut sys, &dev, MAPPER, &ticket, &restart_clock());
    if let Some(c) = &o.cleanup {
        eprintln!("ALP-OS Live: restart unlock: cleanup: {c}");
    }
    if o.taken == Taken::Opened
        && let Err(e) = mount()
    {
        // Never left unlocked without a mount: the password opens it again.
        let closed = run("cryptsetup", &["close", MAPPER]).map_or_else(
            |c| format!("; not closed: {c}"),
            |_| "; closed again".into(),
        );
        return Taken::NotUsed(format!("the index opened but did not mount: {e}{closed}"));
    }
    o.taken
}

/// One opening of the index at a time: with the password (alpd's `unlock`
/// and sign-in) or with a planned restart's one-time key.
pub static OPENING: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// The one-time key is opening the index now (a password opening waits).
static AUTO_OPENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct AutoOpening;

impl AutoOpening {
    fn start() -> Self {
        AUTO_OPENING.store(true, std::sync::atomic::Ordering::SeqCst);
        AutoOpening
    }
}

impl Drop for AutoOpening {
    fn drop(&mut self) {
        AUTO_OPENING.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The opening lock for a password opening: at once when free; waited for
/// while the one-time key opens the index (seconds); None while another
/// password opening runs (it can take long: "index.busy").
pub fn opening_lock() -> Option<std::sync::MutexGuard<'static, ()>> {
    take_opening(&OPENING, &AUTO_OPENING)
}

fn take_opening<'a>(
    m: &'a std::sync::Mutex<()>,
    auto: &std::sync::atomic::AtomicBool,
) -> Option<std::sync::MutexGuard<'a, ()>> {
    use std::sync::TryLockError;
    match m.try_lock() {
        Ok(g) => Some(g),
        Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(TryLockError::WouldBlock) if auto.load(std::sync::atomic::Ordering::SeqCst) => {
            Some(m.lock().unwrap_or_else(|e| e.into_inner()))
        }
        Err(TryLockError::WouldBlock) => None,
    }
}

// ------------------------------------------- password change (ADR 0054)

/// The change slot's key (slot 29), inside the index (never outside it).
const CHANGE_KEY_REL: &str = "keys/change.key";
/// The check of the recovery words (ADR 0054), inside the index.
const WORDS_CHECK_REL: &str = "keys/words.check";
/// Names the new password's slot while a change runs.
const CHANGE_MARKER_REL: &str = "keys/password-change";
const CHANGE_MARKER_MAGIC: &str = "alp-password-change 1";
/// One password change step at a time (change, settle, change slot made).
static CHANGE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn change_lock() -> std::sync::MutexGuard<'static, ()> {
    CHANGE.lock().unwrap_or_else(|e| e.into_inner())
}

fn kept_key(rel: &str) -> Option<alp_crypto::keys::UnlockKey> {
    kept_key_at(&path(rel))
}

pub(crate) fn kept_key_at(at: &Path) -> Option<alp_crypto::keys::UnlockKey> {
    let text = zeroize::Zeroizing::new(fs::read_to_string(at).ok()?);
    alp_crypto::keys::UnlockKey::from_hex(&text).ok()
}

fn store_key(rel: &str, key: &alp_crypto::keys::UnlockKey) -> Result<(), String> {
    store_key_at(&path(rel), key)
}

pub(crate) fn store_key_at(at: &Path, key: &alp_crypto::keys::UnlockKey) -> Result<(), String> {
    // 64 bytes, allocated once (never moved, see restart_unlock).
    let mut text = zeroize::Zeroizing::new(Vec::with_capacity(alp_crypto::keys::UNLOCK_KEY_HEX));
    key.write_hex(&mut *text).map_err(|e| e.to_string())?;
    let text = std::str::from_utf8(&text).map_err(|e| e.to_string())?;
    write_atomic(at, text)
}

fn remove_synced(p: &Path) -> Result<(), String> {
    match fs::remove_file(p) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    }
    fs::File::open(p.parent().unwrap_or(Path::new("/")))
        .and_then(|d| d.sync_all())
        .map_err(|e| e.to_string())
}

/// An encrypted index that is open and not being encrypted: the only one
/// whose password can change through key slots.
fn encrypted_open() -> bool {
    configured().is_some() && !plain() && is_open() && !encrypting() && encrypt_step().is_none()
}

/// Keep the check of the recovery `words` (ADR 0054) inside the open
/// encrypted index, with a new random salt. Called right after a code was
/// committed. Nothing for an unprotected index (it has no words).
pub fn words_check_write(words: &[String]) -> Result<(), String> {
    if configured().is_none() || plain() || !is_open() {
        return Ok(());
    }
    let mut salt = [0u8; crate::wordcheck::SALT_BYTES];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut salt))
        .map_err(|e| format!("no random numbers: {e}"))?;
    let archive = words_archive_id().ok_or("no archive is set up")?;
    let check = crate::wordcheck::Check::make(&archive, words, salt);
    zeroize::Zeroize::zeroize(&mut salt);
    write_atomic(&path(WORDS_CHECK_REL), &check.render())
}

/// Remove the check (synced): before a recovery code is committed, and at
/// Start over. Missing: nothing to do.
pub fn words_check_remove() -> Result<(), String> {
    if !is_open() {
        return Ok(());
    }
    remove_synced(&path(WORDS_CHECK_REL))
}

/// The archive a words' check belongs to: the pool's file system, else the
/// folder archive's file system and id. None: no archive set up.
fn words_archive_id() -> Option<String> {
    if let Some(r) = crate::pool::record() {
        return Some(format!("pool:{}", r.fs_uuid));
    }
    crate::archive::record().map(|r| format!("folder:{}:{}", r.fs_uuid, r.id))
}

/// The check of the words, if the open index has a valid one for the
/// archive set up now. A check of another archive (forgotten, replaced,
/// restored) is removed and never counts.
pub fn words_check() -> Option<crate::wordcheck::Check> {
    if !is_open() {
        return None;
    }
    let text = zeroize::Zeroizing::new(fs::read_to_string(path(WORDS_CHECK_REL)).ok()?);
    let check = crate::wordcheck::Check::parse(&text)?;
    if words_archive_id().as_deref() != Some(check.archive()) {
        if let Err(e) = words_check_remove() {
            eprintln!("ALP-OS Live: a words' check of another archive stays: {e}");
        }
        return None;
    }
    Some(check)
}

/// `Ok(None)`: none, or one that names nothing. An error is neither: the
/// marker may be there, and must not be taken for a damaged one.
fn marker_read() -> Result<Option<u8>, String> {
    let text = match fs::read(path(CHANGE_MARKER_REL)) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("the note about the password change: {e}")),
    };
    let mut l = text.lines();
    Ok((l.next() == Some(CHANGE_MARKER_MAGIC))
        .then(|| l.next()?.strip_prefix("slot ")?.trim().parse().ok())
        .flatten())
}

fn marker_write(slot: Option<u8>) -> Result<(), String> {
    match slot {
        Some(n) => write_atomic(
            &path(CHANGE_MARKER_REL),
            &format!("{CHANGE_MARKER_MAGIC}\nslot {n}\n"),
        ),
        None => remove_synced(&path(CHANGE_MARKER_REL)),
    }
}

/// After the typed password opened the index (sign-in, setup, unlock):
/// make the change slot 29 once (ADR 0054), also with serious encryption.
/// `Ok(true)`: made now. Never logs a secret.
pub fn change_key_ensure(password: &str) -> Result<bool, String> {
    let _one = change_lock();
    if !encrypted_open() {
        return Ok(false);
    }
    let (name, _) = index_partition()?;
    let stored = kept_key(CHANGE_KEY_REL);
    alp_storage::password_change::ensure_change_key(
        &mut alp_storage::pool::System,
        &format!("/dev/{name}"),
        password,
        stored.as_ref(),
        &mut |key| store_key(CHANGE_KEY_REL, key),
    )
    .map_err(|e| e.detail)
}

pub use alp_storage::password_change::Settled as ChangeSettled;

/// After the typed password opened the index: a change a power cut left is
/// finished or undone; the typed password wins (ADR 0054). None: no change
/// was left.
pub fn password_change_settle(typed: &str) -> Result<Option<ChangeSettled>, String> {
    let _one = change_lock();
    if !encrypted_open() {
        return Ok(None);
    }
    let Some(n) = marker_read()? else {
        // A damaged marker names nothing: it goes (the slots stay as they
        // are; both passwords may open until the next change).
        if path(CHANGE_MARKER_REL).exists() {
            marker_write(None)?;
        }
        return Ok(None);
    };
    let (name, _) = index_partition()?;
    let done = alp_storage::password_change::settle(
        &mut alp_storage::pool::System,
        &format!("/dev/{name}"),
        n,
        typed,
    )
    .map_err(|e| e.detail)?;
    marker_write(None)?;
    Ok(Some(done))
}

/// The kept key that proves a change now: the change slot's, else the
/// restart slot's (ADR 0054).
fn change_proof_key(dev: &str) -> Option<(u8, alp_crypto::keys::UnlockKey)> {
    use alp_storage::password_change::{CHANGE_SLOT, Proof, proof_works};
    let mut sys = alp_storage::pool::System;
    [
        (CHANGE_SLOT, CHANGE_KEY_REL),
        (alp_storage::restart_unlock::AUTH_SLOT, RESTART_KEY_REL),
    ]
    .into_iter()
    .find_map(|(slot, rel)| {
        let key = kept_key(rel)?;
        proof_works(&mut sys, dev, &Proof::Key { slot, key: &key })
            .ok()?
            .then_some((slot, key))
    })
}

/// What a password change asks for (ADR 0054). alpd decides, never the
/// client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeMode {
    /// Three of the words, checked against the kept check.
    Words,
    /// All the words (checked against the archive's recovery slots) or the
    /// current password: an archive made before the check existed.
    WordsAll,
    /// The current password.
    Password,
    /// Level "none": there is no password to change.
    NoPassword,
}

impl ChangeMode {
    pub fn name(self) -> &'static str {
        match self {
            ChangeMode::Words => "words",
            ChangeMode::WordsAll => "words_all",
            ChangeMode::Password => "password",
            ChangeMode::NoPassword => "none",
        }
    }
}

/// The mode now. `has_recovery`: the archive has committed recovery words.
pub fn change_mode(has_recovery: bool) -> Result<ChangeMode, Fail> {
    match protection() {
        "none" => return Ok(ChangeMode::NoPassword),
        "console" => return Ok(ChangeMode::Password),
        _ => {}
    }
    if !is_open() {
        return Err(Fail::new("locked", "Type your ALP-OS Password first."));
    }
    if encrypting() || encrypt_step().is_some() {
        return Err(Fail::new(
            "encrypt.running",
            "ALPArchive is being encrypted. Please wait until it is done.",
        ));
    }
    let (name, _) = index_partition()
        .map_err(|e| Fail::new("index.missing", format!("The index was not found: {e}.")))?;
    if !has_recovery || change_proof_key(&format!("/dev/{name}")).is_none() {
        return Ok(ChangeMode::Password);
    }
    Ok(if words_check().is_some() {
        ChangeMode::Words
    } else {
        ChangeMode::WordsAll
    })
}

fn change_failed(e: impl std::fmt::Display) -> Fail {
    Fail::new(
        "password.change_failed",
        format!(
            "The password could not be changed: {e}. Your old password still works; if the change stopped half-way, the new one may work too, and the one you type at the next sign-in is the one kept."
        ),
    )
    .with_code("ALP-KEY-200")
}

/// Replace the index's password with `new` (ADR 0054). The caller checked
/// the words or `current` (the current password, when the mode asked for
/// it) and the new password's rules. Encrypted: the new slot is added and
/// tested before the old one goes, proven by the change key, the restart
/// key or `current`. Console level: the new hash replaces the old one.
/// Never logs a secret.
pub fn change_password(new: &str, current: Option<&str>) -> Result<(), Fail> {
    check_password(new)?;
    let _one = change_lock();
    match protection() {
        "none" => {
            return Err(Fail::new(
                "password.change_none",
                "This ALPArchive has no password to change.",
            ));
        }
        "console" => {
            let h = crypt(new, None).map_err(change_failed)?;
            return write_atomic(&console_hash_path(), &format!("{}\n", h.trim()))
                .map_err(change_failed);
        }
        _ => {}
    }
    if !encrypted_open() {
        return Err(Fail::new("locked", "Type your ALP-OS Password first."));
    }
    if path(CHANGE_MARKER_REL).exists() {
        return Err(Fail::new(
            "password.change_pending",
            "An earlier password change was interrupted. Lock the screen and sign in with the password you use now; then try again.",
        ));
    }
    let (name, _) = index_partition().map_err(change_failed)?;
    let dev = format!("/dev/{name}");
    let key = change_proof_key(&dev);
    use alp_storage::password_change::Proof;
    let proof = match (&key, current) {
        (Some((slot, k)), _) => Proof::Key {
            slot: *slot,
            key: k,
        },
        (None, Some(pw)) => Proof::Password(pw),
        (None, None) => {
            return Err(Fail::new(
                "password.change_again",
                "Please open this page again: your current password is needed this time.",
            ));
        }
    };
    alp_storage::password_change::change(
        &mut alp_storage::pool::System,
        &dev,
        &proof,
        new,
        marker_read().map_err(change_failed)?,
        &mut marker_write,
    )
    .map(drop)
    .map_err(|e| change_failed(e.detail))
}

pub(crate) fn write_atomic(path: &Path, body: &str) -> Result<(), String> {
    // A fresh state (the installed disk's, setup v3) has no live/ yet.
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // 0600: also the console hash and the phone password (review of T35).
    crate::pool::write_atomic(path, body.as_bytes(), 0o600)
}

/// The ESP that still carries the installer's "not finished" mark on a disk
/// that is in use: the index `index` (PARTUUID) of this system is on it. No
/// index yet: maybe a truly unfinished install, which keeps its mark.
fn marked_esp<'a>(d: &'a DiskInfo, index: Option<&str>) -> Option<&'a str> {
    let index = index?;
    let has = |p: &&PartitionInfo| p.partition_uuid.eq_ignore_ascii_case(index);
    d.partitions.iter().find(has)?;
    d.partitions
        .iter()
        .find(|p| p.label == UNFINISHED_LABEL)
        .map(|p| p.name.as_str())
}

/// The installer's last step, when a power cut came before it: the system
/// works and is used, so its disk must not look unfinished (ADR 0069). Run at
/// every healthy start (alp-healthy-report.service); nothing waits for it.
fn clear_install_mark() -> Result<(), String> {
    let r = inspect::inspect(&inspect::Roots::system());
    let d = crate::target::system_disk(&r.disks).ok_or("the system disk was not found")?;
    let Some(part) = marked_esp(d, configured().as_deref()) else {
        return Ok(());
    };
    let n = fs::read_to_string(format!("/sys/class/block/{part}/partition"))
        .map_err(|e| format!("{part}: {e}"))?;
    // The kernel is not told: a name changes nothing it uses.
    let disk = format!("/dev/{}", d.id.0);
    run(
        "sfdisk",
        &["--no-tell-kernel", "--part-label", &disk, n.trim(), "esp"],
    )
    .map(|_| ())
}

/// `alpctl live index …`: `check` (is open; for the unit), `close`,
/// `tpm-unlock` and `installed` ([`clear_install_mark`]).
pub fn cli(args: &[&str]) -> i32 {
    let r = match args {
        ["check"] if is_open() => Ok(()),
        ["check"] => Err("the index is locked".to_string()),
        ["close"] => close(),
        ["tpm-unlock"] => tpm_unlock().map(|done| {
            println!("{}", if done { "opened" } else { "nothing to do" });
        }),
        ["installed"] => clear_install_mark(),
        _ => Err("usage: alpctl live index check | close | tpm-unlock | installed".into()),
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("ALP-OS Live: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{UnlockStep, marked_esp, take_opening, unlock_steps};

    #[test]
    fn an_unfinished_wipe_goes_on_the_way_it_began() {
        use crate::wipe::Mode;
        for mode in [Mode::Quick, Mode::Secure] {
            assert_eq!(
                parse_wipe_note(&wipe_note("AB-12", mode)),
                Some(("AB-12".to_string(), mode))
            );
        }
        // As versions before wrote it, and one that cannot be read.
        assert_eq!(
            parse_wipe_note("AB-12"),
            Some(("AB-12".into(), Mode::Secure))
        );
        assert_eq!(
            parse_wipe_note("AB-12\nqui"),
            Some(("AB-12".into(), Mode::Secure))
        );
        assert_eq!(parse_wipe_note("\nquick\n"), None);
        assert_eq!(parse_wipe_note(""), None);
    }

    #[test]
    fn settings_that_cannot_be_read_are_not_replaced() {
        let d = std::env::temp_dir().join(format!("alp-indexconf-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let at = d.join("index.toml");
        let put = |k: &'static str| {
            change_config(&at, move |t| {
                t.insert(k.into(), "x".into());
            })
        };
        let _ = fs::remove_file(&at);
        put("partuuid").unwrap();
        put("level").unwrap();
        let text = fs::read_to_string(&at).unwrap();
        assert!(
            text.contains("partuuid") && text.contains("level"),
            "{text}"
        );
        for bad in [&b"partuuid = \"a"[..], &b"\xff\xfe"[..]] {
            fs::write(&at, bad).unwrap();
            assert!(put("encrypt").is_err());
            assert_eq!(fs::read(&at).unwrap(), bad);
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn little_unwritten_data_may_wait_for_the_index_only() {
        use std::fs;
        let d = std::env::temp_dir().join(format!("alp-bdi-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for (fs_id, dev) in [("other", "sda1"), ("index", "sdc7")] {
            fs::create_dir_all(d.join(fs_id).join("devices").join(dev)).unwrap();
            fs::create_dir_all(d.join(fs_id).join("bdi")).unwrap();
        }
        // As /dev/mapper/alp-index: a link to the kernel's name.
        fs::write(d.join("sdc7"), "").unwrap();
        std::os::unix::fs::symlink("sdc7", d.join("alp-index")).unwrap();
        super::limit_unwritten(&d, d.join("alp-index").to_str().unwrap()).unwrap();
        let read = |f: &str| fs::read_to_string(d.join("index/bdi").join(f)).unwrap();
        assert_eq!(read("strict_limit"), "1");
        assert_eq!(read("max_bytes"), "16777216");
        assert_eq!(fs::read_dir(d.join("other/bdi")).unwrap().count(), 0);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_a_system_in_use_loses_the_unfinished_mark() {
        use alp_hw::{DiskId, DiskInfo, DiskTransport, PartitionInfo};
        let part = |name: &str, label: &str| PartitionInfo {
            name: name.into(),
            partition_uuid: format!("uuid-{name}"),
            type_uuid: String::new(),
            label: label.into(),
            size_bytes: 1,
        };
        let disk = |esp: &str| DiskInfo {
            id: DiskId("sda".into()),
            model: String::new(),
            serial: None,
            size_bytes: 1,
            transport: DiskTransport::Sata,
            rotational: false,
            removable: false,
            is_system_disk: true,
            partitions: vec![part("sda1", esp), part("sda7", "alp-index")],
        };
        let d = disk("alp-installing");
        assert_eq!(marked_esp(&d, Some("UUID-sda7")), Some("sda1"));
        // No index made yet, or it is on another disk: the mark stays.
        assert_eq!(marked_esp(&d, None), None);
        assert_eq!(marked_esp(&d, Some("uuid-sdb1")), None);
        assert_eq!(marked_esp(&disk("esp"), Some("uuid-sda7")), None);
    }

    #[test]
    fn a_program_that_repeats_the_password_does_not_reach_the_log() {
        let e = super::run_stdin_at(
            None,
            "sh",
            &["-c", "read p; echo \"no: $p\" >&2; exit 1"],
            "made-up horse 9\n",
        );
        let e = e.unwrap_err();
        assert!(e.ends_with("no: <hidden>"), "{e}");
    }

    #[test]
    fn every_unlock_checks_the_password_before_it_mounts() {
        use UnlockStep::*;
        for open in [false, true] {
            for mapped in [false, true] {
                for resume in [false, true] {
                    let steps = unlock_steps(open, mapped, resume);
                    let proof = steps.iter().position(|s| matches!(s, Check | Open));
                    assert!(proof.is_some(), "{open} {mapped} {resume}: {steps:?}");
                    if let Some(m) = steps.iter().position(|s| *s == Mount) {
                        assert!(proof < Some(m), "{steps:?}");
                    }
                }
            }
        }
        // Opened by a planned restart's key (mapped, not yet mounted, or
        // mounted): the password is checked, never skipped.
        assert_eq!(unlock_steps(false, true, false), [Check, Mount]);
        assert_eq!(unlock_steps(true, true, false), [Check]);
        assert_eq!(unlock_steps(false, false, false), [Open, Mount]);
    }

    #[test]
    fn a_password_opening_waits_for_the_one_time_key() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        let m = Arc::new(Mutex::new(()));
        let auto = Arc::new(AtomicBool::new(false));
        // Another password opening runs: busy at once.
        let g = m.lock().unwrap();
        assert!(take_opening(&m, &auto).is_none());
        drop(g);
        assert!(take_opening(&m, &auto).is_some());
        // The one-time key opens the index: the password opening waits.
        auto.store(true, Ordering::SeqCst);
        let held = m.lock().unwrap();
        let (m2, a2) = (Arc::clone(&m), Arc::clone(&auto));
        let t = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            let got = take_opening(&m2, &a2).is_some();
            (got, start.elapsed())
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        auto.store(false, Ordering::SeqCst);
        drop(held);
        let (got, waited) = t.join().unwrap();
        assert!(got && waited >= std::time::Duration::from_millis(250));
    }

    #[test]
    fn a_partition_with_a_volume_is_not_formatted_without_a_reason() {
        use super::Holds::*;
        // Config lost, volume there, no cut-off setup, no wipe: refuse.
        assert!(!super::reuse_allowed(false, false, Volume));
        assert!(!super::reuse_allowed(false, false, Unknown));
        // Empty, or an encrypted volume whose keys were erased: fine.
        assert!(super::reuse_allowed(false, false, Nothing));
        // A setup cut off by a power cut may go on, a wipe may finish.
        assert!(super::reuse_allowed(true, false, Volume));
        assert!(super::reuse_allowed(false, true, Unknown));
    }

    #[test]
    fn key_slots_are_counted_from_the_dump() {
        let with = "LUKS header information\nKeyslots:\n  0: luks2\n\tKey:        512 bits\n  1: luks2\n\tKey: x\nTokens:\n  0: systemd-tpm2\nDigests:\n  0: pbkdf2\n";
        assert_eq!(super::luks_active_slots(with), Some(2));
        let none = "LUKS header information\nKeyslots:\nTokens:\nDigests:\n  0: pbkdf2\n";
        assert_eq!(super::luks_active_slots(none), Some(0));
        assert_eq!(super::luks_active_slots(""), None);
    }

    #[test]
    fn only_a_stick_with_room_gets_update_slots() {
        assert_eq!(repart_dir(None), REPART_DIR);
        assert_eq!(repart_dir(Some(16 << 30)), REPART_DIR);
        assert_eq!(repart_dir(Some((28 << 30) - 1)), REPART_DIR);
        assert_eq!(repart_dir(Some(28 << 30)), REPART_UPDATE_DIR);
        assert_eq!(repart_dir(Some(128 << 30)), REPART_UPDATE_DIR);
    }

    #[test]
    fn a_pending_wipe_is_found_by_partuuid_and_type_only() {
        let parts = vec![
            ("sdb1".to_string(), "AAAA".to_string(), "esp".to_string()),
            (
                "sdb3".to_string(),
                "bbbb".to_string(),
                super::TYPE_UUID.to_string(),
            ),
            ("sdc1".to_string(), "CCCC".to_string(), "data".to_string()),
        ];
        // The kernel name may differ from the boot that wrote the marker.
        assert_eq!(
            super::index_part_by_uuid(&parts, "BBBB").as_deref(),
            Some("sdb3")
        );
        // Right PARTUUID but not the index type: refused.
        assert_eq!(super::index_part_by_uuid(&parts, "cccc"), None);
        assert_eq!(super::index_part_by_uuid(&parts, "sdb3"), None);
    }

    #[test]
    fn easy_passwords_have_12_plain_characters() {
        let p = super::easy_password(&[0, 31, 32, 255, 7, 8, 9, 10, 11, 12, 13, 14, 99]);
        assert_eq!(p.chars().count(), 12);
        assert!(
            p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
        assert!(!p.contains(['0', 'o', '1', 'l']));
    }

    #[test]
    fn console_hash_checks_the_password() {
        // The system's openssl, as on the stick.
        let h = super::crypt("correct horse", None).unwrap();
        let salt = super::crypt_salt(&h).unwrap();
        assert_eq!(super::crypt("correct horse", Some(salt)).unwrap(), h);
        assert_ne!(super::crypt("correct horsf", Some(salt)).unwrap(), h);
    }

    #[test]
    fn the_config_is_written_into_a_fresh_state_too() {
        // CI 2026-12-05: on an installed disk's new alp-state there is no
        // live/ folder yet (setup v3 helper): the index config must still
        // be written ("No such file or directory" before).
        let dir = std::env::temp_dir().join(format!("alp-index-wa-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let f = dir.join("live/index.toml");
        super::write_atomic(&f, "x = 1\n").unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "x = 1\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn crypt_salt_reads_sha512_crypt_lines() {
        assert_eq!(super::crypt_salt("$6$abcDEF12$hashhash"), Some("abcDEF12"));
        assert_eq!(super::crypt_salt("$5$abc$x"), None);
        assert_eq!(super::crypt_salt("$6$$x"), None);
        assert_eq!(super::crypt_salt("$6$abc"), None);
    }

    use super::*;

    #[test]
    fn the_pool_follows_the_chosen_level_and_never_guesses() {
        let cfg = |s: &str| Ok(Some(s.parse::<toml::Table>().unwrap()));
        let plain = || Ok::<bool, String>(false);
        let luks = || Ok::<bool, String>(true);
        let p = "partuuid = \"abc\"\n";
        // No encryption chosen, the index really is plain: no LUKS.
        for level in ["none", "console"] {
            let c = cfg(&format!("{p}protection = \"{level}\"\n"));
            assert_eq!(files_encrypted_from(c, false, plain), Ok(false));
        }
        // An encrypted level (no protection key), LUKS index: encrypted.
        assert_eq!(files_encrypted_from(cfg(p), false, luks), Ok(true));
        // Unsure: always an error, never a default.
        let none = format!("{p}protection = \"none\"\n");
        assert!(files_encrypted_from(Err("io".into()), false, luks).is_err());
        assert!(files_encrypted_from(Ok(None), false, luks).is_err());
        assert!(files_encrypted_from(cfg("protection = \"none\"\n"), false, plain).is_err());
        assert!(files_encrypted_from(cfg(&none), true, plain).is_err());
        assert!(files_encrypted_from(cfg(&none), false, || Err("timeout".into())).is_err());
        assert!(files_encrypted_from(cfg(p), false, || Err("timeout".into())).is_err());
        assert!(
            files_encrypted_from(cfg(&format!("{p}protection = \"odd\"\n")), false, luks).is_err()
        );
        assert!(files_encrypted_from(cfg(&format!("{p}protection = 1\n")), false, luks).is_err());
        // The setting and the disk disagree: stop.
        assert!(files_encrypted_from(cfg(&none), false, luks).is_err());
        assert!(files_encrypted_from(cfg(p), false, plain).is_err());
    }

    #[test]
    fn password_rules() {
        assert_eq!(
            check_password("short").unwrap_err().key,
            "password.too_short"
        );
        assert!(check_password("eight ch").is_ok());
        assert!(check_password("Ünïcödé-ok").is_ok());
        assert_eq!(
            check_password("tab\there!").unwrap_err().key,
            "password.invalid"
        );
        assert!(check_password(&"x".repeat(129)).is_err());
    }

    #[test]
    fn space_levels() {
        let g = 1u64 << 30;
        assert_eq!(space_level(100 * g, 50 * g, 10), "ok");
        assert_eq!(space_level(100 * g, 9 * g, 10), "low");
        assert_eq!(space_level(100 * g, g, 10), "full");
        // Small index: the reserve is at least 512 MiB.
        assert_eq!(space_level(8 * g, 400 << 20, 10), "full");
    }
}

#[cfg(test)]
mod wait_tests {
    use super::until;
    use std::time::Duration;

    #[test]
    fn a_partition_that_comes_late_is_waited_for() {
        let mut asked = 0;
        let mut ask = |from| {
            until(Duration::from_secs(5), Duration::ZERO, || {
                asked += 1;
                (asked >= from).then_some(asked)
            })
        };
        assert_eq!(ask(1), Some(1), "there at once: no waiting");
        assert_eq!(ask(4), Some(4));
        // And not for ever.
        assert_eq!(until(Duration::ZERO, Duration::ZERO, || None::<u8>), None);
    }
}
