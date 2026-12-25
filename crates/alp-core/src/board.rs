// SPDX-License-Identifier: AGPL-3.0-or-later
//! One copy of something slow to find out, made by one thread at a time and
//! read by everybody (review 2026-12-25, R3: the state answer asked the
//! disks itself; with one sick disk every question hung, and the screen
//! asked again every 20 seconds until alpd took no more connections).
//!
//! Who asks gets a copy that was begun after the question, so what a request
//! just changed is in the next answer. When that takes too long, it gets
//! the last finished copy and how old that is; nobody waits longer, however
//! long the disk hangs, and no second thread starts on it.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub struct Board<T> {
    inner: Mutex<Inner<T>>,
    change: Condvar,
}

struct Inner<T> {
    /// Copies begun and the newest one finished, counted from 1.
    begun: u64,
    done: u64,
    /// The newest one that ended without an answer (a bug in it).
    failed: u64,
    /// A copy begun before this is too old for every question.
    not_before: Option<Instant>,
    /// Since when the one under way is under way.
    since: Option<Instant>,
    /// The last finished copy, and when it was begun.
    last: Option<(Arc<T>, Instant)>,
}

/// An answer of [`Board::ask`].
pub struct Copy<T> {
    pub value: Arc<T>,
    /// `None`: begun after the question (or new enough for it). Else its age.
    pub old: Option<Duration>,
}

impl<T: Send + Sync + 'static> Board<T> {
    pub const fn new() -> Self {
        Board {
            inner: Mutex::new(Inner {
                begun: 0,
                done: 0,
                failed: 0,
                not_before: None,
                since: None,
                last: None,
            }),
            change: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<T>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next answer is begun after now, whatever its question allows.
    pub fn forget(&self) {
        self.lock().not_before = Some(Instant::now());
    }

    /// A copy at most `age` old (zero: begun after this question), made with
    /// `make` when there is none; at most `wait` is waited for it. `None`:
    /// none was ever finished.
    pub fn ask(
        self: &Arc<Self>,
        age: Duration,
        wait: Duration,
        make: impl Fn() -> T + Send + Sync + 'static,
    ) -> Option<Copy<T>> {
        let make = Arc::new(make);
        let end = Instant::now() + wait;
        let mut i = self.lock();
        if let Some((v, at)) = &i.last
            && !age.is_zero()
            && at.elapsed() < age
            && i.not_before.is_none_or(|t| *at >= t)
        {
            return Some(Copy {
                value: Arc::clone(v),
                old: None,
            });
        }
        let want = i.begun + 1;
        loop {
            if i.done >= want
                && let Some((v, _)) = &i.last
            {
                return Some(Copy {
                    value: Arc::clone(v),
                    old: None,
                });
            }
            let now = Instant::now();
            // One that hangs already is not waited for once more.
            let hangs = i.since.is_some_and(|t| now - t >= wait);
            if now >= end || i.failed >= want || (hangs && i.last.is_some()) {
                return i.last.as_ref().map(|(v, at)| Copy {
                    value: Arc::clone(v),
                    old: Some(at.elapsed()),
                });
            }
            if i.since.is_none() {
                i = self.begin(i, &make);
                continue;
            }
            i = self
                .change
                .wait_timeout(i, end - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn begin<'a, F: Fn() -> T + Send + Sync + 'static>(
        self: &'a Arc<Self>,
        mut i: MutexGuard<'a, Inner<T>>,
        make: &Arc<F>,
    ) -> MutexGuard<'a, Inner<T>> {
        let (me, make) = (Arc::clone(self), Arc::clone(make));
        let at = Instant::now();
        i.begun += 1;
        i.since = Some(at);
        let n = i.begun;
        let r = std::thread::Builder::new()
            .name("board".into())
            .spawn(move || {
                // A panic in it (a bug) leaves the last copy, not a board
                // that waits for ever.
                let v = alp_live::job::caught(|| make());
                let mut i = me.lock();
                i.since = None;
                match v {
                    Some(v) => {
                        i.done = n;
                        i.last = Some((Arc::new(v), at));
                    }
                    None => i.failed = n,
                }
                drop(i);
                me.change.notify_all();
            });
        if let Err(e) = r {
            // No thread to be had: not tried again without a pause.
            eprintln!("alpd: no thread for a look: {e}");
            i.since = None;
            drop(i);
            std::thread::sleep(Duration::from_millis(200));
            i = self.lock();
        }
        i
    }
}

impl<T: Send + Sync + 'static> Default for Board<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;

    const LONG: Duration = Duration::from_secs(20);
    const SHORT: Duration = Duration::from_millis(60);

    #[test]
    fn what_was_changed_before_the_question_is_in_the_answer() {
        let b = Arc::new(Board::new());
        let n = Arc::new(AtomicU32::new(0));
        for want in 1..=50 {
            n.store(want, Ordering::SeqCst);
            let m = Arc::clone(&n);
            let c = b
                .ask(Duration::ZERO, LONG, move || m.load(Ordering::SeqCst))
                .unwrap();
            assert_eq!((*c.value, c.old), (want, None));
        }
    }

    /// The question comes while a copy is under way that may have read the
    /// old value already: that one is not the answer.
    #[test]
    fn a_copy_begun_before_the_question_is_not_its_answer() {
        let b = Arc::new(Board::new());
        let n = Arc::new(AtomicU32::new(1));
        let (read, was_read) = mpsc::channel();
        let (go, may_go) = mpsc::channel::<()>();
        let may_go = Mutex::new(may_go);
        let (b2, n2) = (Arc::clone(&b), Arc::clone(&n));
        let first = std::thread::spawn(move || {
            b2.ask(Duration::ZERO, LONG, move || {
                let v = n2.load(Ordering::SeqCst);
                read.send(()).unwrap();
                may_go.lock().unwrap().recv().unwrap();
                v
            })
            .map(|c| *c.value)
        });
        was_read.recv().unwrap();
        n.store(2, Ordering::SeqCst);
        let n3 = Arc::clone(&n);
        let b3 = Arc::clone(&b);
        let second = std::thread::spawn(move || {
            b3.ask(Duration::ZERO, LONG, move || n3.load(Ordering::SeqCst))
                .map(|c| *c.value)
        });
        std::thread::sleep(SHORT);
        go.send(()).unwrap();
        // The first may get the newer one too, when it wakes up later.
        assert!(first.join().unwrap().is_some());
        assert_eq!(second.join().unwrap(), Some(2));
    }

    #[test]
    fn a_hanging_look_gives_the_last_copy_and_starts_no_second_thread() {
        let b = Arc::new(Board::new());
        assert_eq!(
            *b.ask(Duration::ZERO, LONG, || 7u32).unwrap().value,
            7,
            "a good look first"
        );
        let begun = Arc::new(AtomicU32::new(0));
        let (go, may_go) = mpsc::channel::<()>();
        let may_go = Arc::new(Mutex::new(may_go));
        let hang = |b: &Arc<Board<u32>>| {
            let (n, wait) = (Arc::clone(&begun), Arc::clone(&may_go));
            b.ask(Duration::ZERO, SHORT, move || {
                n.fetch_add(1, Ordering::SeqCst);
                let _ = wait.lock().unwrap().recv();
                8
            })
            .unwrap()
        };
        let c = hang(&b);
        assert_eq!(*c.value, 7);
        assert!(c.old.is_some());
        // From now on nobody waits for it.
        let t = Instant::now();
        for _ in 0..500 {
            assert_eq!(*hang(&b).value, 7);
        }
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert_eq!(begun.load(Ordering::SeqCst), 1);
        // The disk answers again: so does the board.
        drop(go);
        assert_eq!(*b.ask(Duration::ZERO, LONG, || 9).unwrap().value, 9);
    }

    #[test]
    fn without_any_copy_the_wait_ends_too() {
        let b: Arc<Board<u32>> = Arc::new(Board::new());
        let (_go, may_go) = mpsc::channel::<()>();
        let may_go = Mutex::new(may_go);
        let c = b.ask(Duration::ZERO, SHORT, move || {
            let _ = may_go.lock().unwrap().recv();
            1
        });
        assert!(c.is_none());
    }

    #[test]
    fn a_new_enough_copy_is_used_until_it_is_forgotten() {
        let b = Arc::new(Board::new());
        let n = Arc::new(AtomicU32::new(0));
        let ask = || {
            let n = Arc::clone(&n);
            let c = b.ask(LONG, LONG, move || n.fetch_add(1, Ordering::SeqCst));
            *c.unwrap().value
        };
        assert_eq!((ask(), ask()), (0, 0));
        b.forget();
        assert_eq!((ask(), ask()), (1, 1));
    }

    #[test]
    fn a_look_that_fails_leaves_the_last_copy() {
        let b = Arc::new(Board::new());
        b.ask(Duration::ZERO, LONG, || 1u32).unwrap();
        let c = b
            .ask(Duration::ZERO, LONG, || panic!("a bug"))
            .map(|c| (*c.value, c.old.is_some()));
        assert_eq!(c, Some((1, true)));
        assert_eq!(*b.ask(Duration::ZERO, LONG, || 3).unwrap().value, 3);
    }
}
