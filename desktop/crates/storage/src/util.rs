use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use thiserror::Error;
use tokio::sync::{Mutex, Notify, watch};

#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub jitter_ratio: f64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(30),
            jitter_ratio: 0.2,
        }
    }
}

pub fn calculate_backoff(
    attempt: u32,
    base_delay: Duration,
    max_delay: Duration,
    jitter_ratio: f64,
    random_fraction: f64,
) -> Duration {
    let exponent = attempt.saturating_sub(1).min(31);
    let multiplier = 1u64 << exponent;
    let base = base_delay.saturating_mul(multiplier.min(u32::MAX as u64) as u32);
    let bounded = base.min(max_delay);
    let ratio = jitter_ratio.clamp(0.0, 1.0);
    let random = random_fraction.clamp(0.0, 1.0);
    let jitter = bounded.as_secs_f64() * ratio * random;
    let millis = ((bounded.as_secs_f64() + jitter) * 1000.0).round() as u64;
    Duration::from_millis(millis)
}

pub async fn retry<T, E, F, Fut>(policy: &RetryPolicy, mut operation: F) -> Result<T, E>
where
    F: FnMut(u32) -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let attempts = policy.max_attempts.max(1);
    let mut attempt = 1;
    loop {
        match operation(attempt).await {
            Ok(value) => return Ok(value),
            Err(error) if attempt >= attempts => return Err(error),
            Err(_) => {
                let delay = calculate_backoff(
                    attempt,
                    policy.base_delay,
                    policy.max_delay,
                    policy.jitter_ratio,
                    random_fraction(),
                );
                tokio::time::sleep(delay).await;
                attempt += 1;
            }
        }
    }
}

fn random_fraction() -> f64 {
    let bytes = uuid::Uuid::new_v4().into_bytes();
    let value = u64::from_le_bytes(bytes[..8].try_into().unwrap_or([0; 8]));
    (value as f64) / (u64::MAX as f64)
}

#[derive(Debug)]
struct TokenBucket {
    capacity: f64,
    refill_per_second: f64,
    tokens: f64,
    updated_at: tokio::time::Instant,
}

pub struct RateLimiter {
    bucket: Mutex<TokenBucket>,
    notified: Notify,
}

impl RateLimiter {
    pub fn new(capacity: u32, refill_per_second: u32) -> Self {
        let capacity = capacity.max(1) as f64;
        Self {
            bucket: Mutex::new(TokenBucket {
                capacity,
                refill_per_second: refill_per_second.max(1) as f64,
                tokens: capacity,
                updated_at: tokio::time::Instant::now(),
            }),
            notified: Notify::new(),
        }
    }

    pub async fn acquire(&self) {
        loop {
            let notified = self.notified.notified();
            {
                let mut bucket = self.bucket.lock().await;
                self.refill(&mut bucket);
                if bucket.tokens >= 1.0 {
                    bucket.tokens -= 1.0;
                    return;
                }
            }
            notified.await;
        }
    }

    pub async fn try_acquire(&self) -> bool {
        let mut bucket = self.bucket.lock().await;
        self.refill(&mut bucket);
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    pub async fn available(&self) -> f64 {
        let mut bucket = self.bucket.lock().await;
        self.refill(&mut bucket);
        bucket.tokens
    }

    fn refill(&self, bucket: &mut TokenBucket) {
        let now = tokio::time::Instant::now();
        let elapsed = now
            .saturating_duration_since(bucket.updated_at)
            .as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * bucket.refill_per_second).min(bucket.capacity);
        bucket.updated_at = now;
    }
}

pub trait Cancellable {
    fn cancel(&self);
    fn is_cancelled(&self) -> bool;
}

#[derive(Debug, Clone)]
pub struct CancellationToken {
    sender: watch::Sender<bool>,
    receiver: watch::Receiver<bool>,
}

impl Default for CancellationToken {
    fn default() -> Self {
        let (sender, receiver) = watch::channel(false);
        Self { sender, receiver }
    }
}

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn child(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            receiver: self.receiver.clone(),
        }
    }

    pub async fn cancelled(&self) {
        let mut receiver = self.receiver.clone();
        if *receiver.borrow() {
            return;
        }
        while receiver.changed().await.is_ok() {
            if *receiver.borrow() {
                return;
            }
        }
    }
}

impl Cancellable for CancellationToken {
    fn cancel(&self) {
        let _ = self.sender.send(true);
    }

    fn is_cancelled(&self) -> bool {
        *self.receiver.borrow()
    }
}

pub struct IdGenerator {
    prefix: String,
    counter: AtomicU64,
}

impl IdGenerator {
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
            counter: AtomicU64::new(0),
        }
    }

    pub fn next(&self) -> String {
        let sequence = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        format!("{}-{sequence}-{timestamp}", self.prefix)
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub runtime: PathBuf,
}

impl Paths {
    pub fn for_application(application: &str) -> Result<Self, PathError> {
        let home = dirs::home_dir().ok_or(PathError::HomeNotFound)?;
        let data = dirs::data_dir()
            .ok_or(PathError::DataNotFound)?
            .join(application);
        let cache = dirs::cache_dir()
            .ok_or(PathError::CacheNotFound)?
            .join(application);
        let runtime = std::env::temp_dir().join(application).join("runtime");
        Ok(Self {
            home,
            data,
            cache,
            runtime,
        })
    }

    pub fn ensure(&self) -> Result<(), PathError> {
        for path in [&self.data, &self.cache, &self.runtime] {
            std::fs::create_dir_all(path)?;
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum PathError {
    #[error("home directory is not available")]
    HomeNotFound,
    #[error("data directory is not available")]
    DataNotFound,
    #[error("cache directory is not available")]
    CacheNotFound,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub fn glob_match(pattern: &str, path: &str) -> bool {
    let pattern_parts: Vec<&str> = pattern.split('/').collect();
    let path_parts: Vec<&str> = path.split('/').collect();
    match_segments(&pattern_parts, &path_parts)
}

fn match_segments(pattern: &[&str], path: &[&str]) -> bool {
    let Some(part) = pattern.first().copied() else {
        return path.is_empty();
    };
    if part == "**" {
        if match_segments(&pattern[1..], path) {
            return true;
        }
        return (0..path.len()).any(|index| match_segments(&pattern[1..], &path[index + 1..]));
    }
    let Some(candidate) = path.first().copied() else {
        return false;
    };
    match_segment(part.as_bytes(), candidate.as_bytes())
        && match_segments(&pattern[1..], &path[1..])
}

fn match_segment(pattern: &[u8], path: &[u8]) -> bool {
    match (pattern.first(), path.first()) {
        (None, None) => true,
        (None, _) | (_, None) => false,
        (Some(b'*'), _) => {
            match_segment(&pattern[1..], path)
                || (!path.is_empty() && match_segment(pattern, &path[1..]))
        }
        (Some(b'?'), _) => match_segment(&pattern[1..], &path[1..]),
        (Some(b'['), _) => match_class(pattern, path),
        (Some(expected), Some(actual)) if expected == actual => {
            match_segment(&pattern[1..], &path[1..])
        }
        _ => false,
    }
}

fn match_class(pattern: &[u8], path: &[u8]) -> bool {
    let Some(closing) = pattern.iter().position(|byte| *byte == b']') else {
        return false;
    };
    if path.is_empty() {
        return false;
    }
    let mut class = &pattern[1..closing];
    let negated = class.first() == Some(&b'!');
    if negated {
        class = &class[1..];
    }
    let mut matched = false;
    let mut index = 0;
    while index < class.len() {
        if index + 2 < class.len() && class[index + 1] == b'-' {
            if class[index] <= path[0] && path[0] <= class[index + 2] {
                matched = true;
            }
            index += 3;
        } else {
            if class[index] == path[0] {
                matched = true;
            }
            index += 1;
        }
    }
    matched != negated && match_segment(&pattern[closing + 1..], &path[1..])
}

pub fn glob_files(root: impl AsRef<Path>, pattern: &str) -> Result<Vec<PathBuf>, GlobError> {
    let root = root.as_ref();
    let mut matches = Vec::new();
    for entry in walkdir::WalkDir::new(root).follow_links(false) {
        let entry = entry.map_err(|error| GlobError::Walk(error.to_string()))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let relative = entry
            .path()
            .strip_prefix(root)
            .map_err(|_| GlobError::Walk("path escaped root".to_owned()))?
            .to_string_lossy()
            .replace('\\', "/");
        if glob_match(pattern, &relative) {
            matches.push(entry.path().to_path_buf());
        }
    }
    matches.sort();
    Ok(matches)
}

#[derive(Debug, Error)]
pub enum GlobError {
    #[error("walk error: {0}")]
    Walk(String),
}
