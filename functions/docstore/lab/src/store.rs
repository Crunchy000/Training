//! The world as the db task gives it: object storage and a clock.

use alloc::rc::Rc;
use core::cell::RefCell;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};

use crate::prelude::*;
use crate::Error;

/// Why a put did not store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutErr {
    /// Put only if absent, and there was one (412).
    Exists,
    /// Anything else. The put may or may not have stored.
    Other(String),
}

/// Object storage (S3's rules: a put can be made only if no object has the
/// name, and is then atomic) and a monotonic clock.
pub trait Env {
    /// Milliseconds on this node's monotonic clock.
    fn now_ms(&self) -> u64;
    /// Wait `ms` milliseconds.
    async fn sleep_ms(&self, ms: u64);
    /// 64 random bits (names of runs, nonces).
    fn random(&self) -> u64;
    /// Milliseconds since 1970 (ids' times; 0 if unknown).
    fn unix_ms(&self) -> u64 {
        0
    }
    /// The object `key`, `None` if there is none.
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String>;
    /// `len` bytes of `key` from `off`.
    async fn get_range(&self, key: &str, off: u64, len: u64) -> Result<Option<Vec<u8>>, String>;
    /// Store `body` as `key`; with `if_absent`, only if there is none.
    async fn put(&self, key: &str, body: &[u8], if_absent: bool) -> Result<(), PutErr>;
    /// Every name that starts with `prefix`, sorted.
    async fn list(&self, prefix: &str) -> Result<Vec<String>, String>;
    /// Delete `key` (none there is as good).
    async fn delete(&self, key: &str) -> Result<(), String>;
}

/// Try `f` up to six times, 5, 10, 20, ... ms apart.
pub async fn retry<E: Env, T, F: Future<Output = Result<T, String>>>(env: &E, mut f: impl FnMut() -> F) -> Result<T, Error> {
    let mut wait = 5;
    let mut last = String::new();
    for _ in 0..6 {
        match f().await {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
        env.sleep_ms(wait).await;
        wait *= 2;
    }
    Err(Error::Store(last))
}

/// How many times a read whose bytes do not check out is made again
/// before they are taken to be damaged where they are stored.
pub const CHECKED_TRIES: usize = 4;

/// An object read until its bytes check out: `fetch` (each try with
/// `retry`'s backoff for a call that fails), then `check`, which says what
/// the bytes are, or None if they are not what was written. Bytes damaged
/// on the way are read again; bytes that never check out are `Corrupt`
/// (`what`), never taken for the object. `None`: there is no object.
pub async fn checked<E: Env, T, F: Future<Output = Result<Option<Vec<u8>>, String>>>(
    env: &E,
    what: impl Fn() -> String,
    mut fetch: impl FnMut() -> F,
    check: impl Fn(&[u8]) -> Option<T>,
) -> Result<Option<T>, Error> {
    for _ in 0..CHECKED_TRIES {
        let Some(b) = retry(env, &mut fetch).await? else { return Ok(None) };
        if let Some(t) = check(&b) {
            return Ok(Some(t));
        }
        env.sleep_ms(5).await;
    }
    Err(Error::Corrupt(what()))
}

/// Run every future at once (one task polls them all) and give each one's
/// output in order.
pub async fn join_all<F: Future>(fs: Vec<F>) -> Vec<F::Output> {
    struct All<F: Future> {
        fs: Vec<Option<Pin<Box<F>>>>,
        out: Vec<Option<F::Output>>,
    }
    impl<F: Future> Future for All<F> {
        type Output = Vec<F::Output>;
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            // Every field is Unpin (boxed futures, options of outputs).
            let this = self.get_mut();
            let mut pending = false;
            for (f, o) in this.fs.iter_mut().zip(this.out.iter_mut()) {
                if let Some(fut) = f {
                    match fut.as_mut().poll(cx) {
                        Poll::Ready(v) => {
                            *o = Some(v);
                            *f = None;
                        }
                        Poll::Pending => pending = true,
                    }
                }
            }
            if pending {
                Poll::Pending
            } else {
                Poll::Ready(this.out.iter_mut().filter_map(|o| o.take()).collect())
            }
        }
    }
    impl<F: Future> Unpin for All<F> {}
    let n = fs.len();
    All { fs: fs.into_iter().map(|f| Some(Box::pin(f))).collect(), out: (0..n).map(|_| None).collect() }.await
}

/// `f` of each of `items` (by its index), at most `par` at once; the
/// first error wins.
pub async fn par_map<T, R, F: Future<Output = Result<R, Error>>>(items: &[T], par: usize, f: impl Fn(usize) -> F) -> Result<Vec<R>, Error> {
    let mut out = Vec::with_capacity(items.len());
    let par = par.max(1);
    let mut i = 0;
    while i < items.len() {
        let end = (i + par).min(items.len());
        for r in join_all((i..end).map(&f).collect()).await {
            out.push(r?);
        }
        i = end;
    }
    Ok(out)
}

/// What a store was asked, counted (tests and the status page).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub puts: u64,
    pub puts_refused: u64,
    pub gets: u64,
    pub gets_missing: u64,
    pub lists: u64,
    pub deletes: u64,
    pub bytes_up: u64,
    pub bytes_down: u64,
}

impl core::ops::Sub for Counts {
    type Output = Counts;
    fn sub(self, o: Counts) -> Counts {
        Counts {
            puts: self.puts - o.puts,
            puts_refused: self.puts_refused - o.puts_refused,
            gets: self.gets - o.gets,
            gets_missing: self.gets_missing - o.gets_missing,
            lists: self.lists - o.lists,
            deletes: self.deletes - o.deletes,
            bytes_up: self.bytes_up - o.bytes_up,
            bytes_down: self.bytes_down - o.bytes_down,
        }
    }
}

/// A bucket in memory, with S3's rules for conditional puts.
#[derive(Default)]
pub struct Bucket {
    pub objects: RefCell<alloc::collections::BTreeMap<String, Rc<Vec<u8>>>>,
    pub counts: RefCell<Counts>,
}

impl Bucket {
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let mut c = self.counts.borrow_mut();
        c.gets += 1;
        let r = self.objects.borrow().get(key).map(|b| b.to_vec());
        match &r {
            Some(b) => c.bytes_down += b.len() as u64,
            None => c.gets_missing += 1,
        }
        r
    }
    pub fn get_range(&self, key: &str, off: u64, len: u64) -> Option<Vec<u8>> {
        let mut c = self.counts.borrow_mut();
        c.gets += 1;
        let o = self.objects.borrow();
        let Some(b) = o.get(key) else {
            c.gets_missing += 1;
            return None;
        };
        let s = (off as usize).min(b.len());
        let e = (off.saturating_add(len) as usize).min(b.len());
        c.bytes_down += (e - s) as u64;
        Some(b[s..e].to_vec())
    }
    pub fn put(&self, key: &str, body: &[u8], if_absent: bool) -> Result<(), PutErr> {
        let mut c = self.counts.borrow_mut();
        c.puts += 1;
        let mut o = self.objects.borrow_mut();
        if if_absent && o.contains_key(key) {
            c.puts_refused += 1;
            return Err(PutErr::Exists);
        }
        c.bytes_up += body.len() as u64;
        o.insert(key.to_string(), Rc::new(body.to_vec()));
        Ok(())
    }
    pub fn list(&self, prefix: &str) -> Vec<String> {
        self.counts.borrow_mut().lists += 1;
        self.objects.borrow().range(prefix.to_string()..).take_while(|(k, _)| k.starts_with(prefix)).map(|(k, _)| k.clone()).collect()
    }
    pub fn delete(&self, key: &str) {
        self.counts.borrow_mut().deletes += 1;
        self.objects.borrow_mut().remove(key);
    }
    pub fn counts(&self) -> Counts {
        *self.counts.borrow()
    }
}
