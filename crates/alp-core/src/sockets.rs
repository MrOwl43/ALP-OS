// SPDX-License-Identifier: AGPL-3.0-or-later
//! The console API's Unix sockets (ADR 0040): file permissions decide who may
//! talk to alpd.
//!
//! - `console.sock`, mode 0660, group of the screen's user: the full API.
//! - `phone.sock`, mode 0660, group of the web server: a few routes
//!   (`console::phone_allows`).
//!
//! The folder holds nothing else and is only traversable (0711): the sockets'
//! own modes keep every other user out (connecting needs write permission).
//! Loopback TCP exists only when `ALP_CONSOLE_TCP` names a loopback address;
//! no unit sets it on the installed system.

use std::fs;
use std::io;
use std::net::SocketAddr;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt, chown};
use std::os::unix::net::UnixListener;
use std::path::Path;

pub const API_DIR: &str = "/run/alp/api";
pub const CONSOLE_SOCKET: &str = "/run/alp/api/console.sock";
pub const PHONE_SOCKET: &str = "/run/alp/api/phone.sock";
pub const CONSOLE_GROUP: &str = "alp-kiosk";
pub const PHONE_GROUP: &str = "www-data";
/// Held by the alpd that runs.
pub const LOCK: &str = "/run/alp/alpd.lock";
const GROUP_FILE: &str = "/etc/group";

/// Takes the lock file `path`; an error when another alpd holds it. It is
/// let go when the returned file is dropped (or the program ends).
pub fn only_one(path: &Path) -> io::Result<fs::File> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path)?;
    f.try_lock()?;
    Ok(f)
}

/// The numeric id of group `name` in the text of an `/etc/group` file.
pub fn gid_in(group_file: &str, name: &str) -> Option<u32> {
    group_file.lines().find_map(|l| {
        let mut f = l.split(':');
        (f.next()? == name).then_some(())?;
        f.next()?;
        f.next()?.parse().ok()
    })
}

/// `ALP_CONSOLE_TCP`: a loopback `ip:port`, anything else is refused.
pub fn tcp_addr(v: Option<&str>) -> Option<SocketAddr> {
    let a: SocketAddr = v?.parse().ok()?;
    a.ip().is_loopback().then_some(a)
}

/// A socket path is absolute and has no `.`, `..` or empty parts. Looked at
/// as text: `Path::components` drops a `.` in the middle, so it cannot see one.
fn path_ok(p: &Path) -> bool {
    let Some(s) = p.to_str() else { return false };
    let Some(rest) = s.strip_prefix('/') else {
        return false;
    };
    !rest.is_empty() && rest.split('/').all(|seg| !matches!(seg, "" | "." | ".."))
}

/// Make the folder (0711, root) and bind `path` as a socket of mode 0660,
/// owned by group `gid` when given (`None` only in tests, which are not
/// root). A stale socket at `path` is replaced; anything else there (a file,
/// a folder, a link) is refused.
pub fn bind(path: &Path, gid: Option<u32>) -> io::Result<UnixListener> {
    if !path_ok(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "socket path must be absolute without . or ..",
        ));
    }
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o711))?;
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_socket() => fs::remove_file(path)?,
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "something that is not a socket is in the way",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    // A fresh socket is 0755 under the usual umask: others cannot connect
    // (that needs write permission) in the moment before the final mode.
    let l = UnixListener::bind(path)?;
    if let Some(g) = gid {
        chown(path, None, Some(g))?;
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    Ok(l)
}

/// Bind one of alpd's two sockets, the group read from `/etc/group`.
pub fn bind_group(path: &str, group: &str) -> io::Result<UnixListener> {
    let gid = gid_in(&fs::read_to_string(GROUP_FILE)?, group)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no group {group}")))?;
    bind(Path::new(path), Some(gid))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("alpd-sock-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn socket_is_0660_in_a_traverse_only_folder() {
        let d = tmp("mode");
        let p = d.join("api/console.sock");
        let _l = bind(&p, None).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode(&p), 0o660);
        assert_eq!(mode(p.parent().unwrap()), 0o711);
        assert!(fs::symlink_metadata(&p).unwrap().file_type().is_socket());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_second_alpd_is_refused_until_the_first_ends() {
        let d = tmp("lock");
        let first = only_one(&d.join("l")).unwrap();
        assert!(only_one(&d.join("l")).is_err());
        drop(first);
        assert!(only_one(&d.join("l")).is_ok());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn stale_socket_is_replaced_but_a_file_is_not() {
        let d = tmp("stale");
        let p = d.join("api/phone.sock");
        drop(bind(&p, None).unwrap());
        let _l = bind(&p, None).unwrap();
        let q = d.join("api/other.sock");
        fs::write(&q, "keep").unwrap();
        assert_eq!(
            bind(&q, None).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&q).unwrap(), "keep");
        let dir = d.join("api/dir.sock");
        fs::create_dir(&dir).unwrap();
        assert!(bind(&dir, None).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn odd_paths_are_refused() {
        for p in [
            "",
            "console.sock",
            "/run/alp/../api/x.sock",
            "/run/./x.sock",
            "/",
        ] {
            assert!(bind(Path::new(p), None).is_err(), "{p}");
        }
    }

    #[test]
    fn finds_groups() {
        let g = "root:x:0:\nwww-data:x:33:\nalp-kiosk:x:990:alp-kiosk\nx:x:abc:\n";
        assert_eq!(gid_in(g, "www-data"), Some(33));
        assert_eq!(gid_in(g, "alp-kiosk"), Some(990));
        assert_eq!(gid_in(g, "www"), None);
        assert_eq!(gid_in(g, "x"), None);
        assert_eq!(gid_in("", "root"), None);
    }

    #[test]
    fn tcp_is_loopback_only() {
        assert!(tcp_addr(Some("127.0.0.1:8411")).is_some());
        assert!(tcp_addr(Some("[::1]:8411")).is_some());
        for bad in [
            "0.0.0.0:8411",
            "192.168.0.5:8411",
            "localhost:8411",
            "8411",
            "",
        ] {
            assert!(tcp_addr(Some(bad)).is_none(), "{bad}");
        }
        assert!(tcp_addr(None).is_none());
    }
}
