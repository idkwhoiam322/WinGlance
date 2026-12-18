//! Metrolist album-cover fallback (opt-in, off by default).
//!
//! Metrolist's desktop SMTC integration can publish a track with no thumbnail
//! at all: for some tracks its own cover URL is empty, so Windows receives no
//! image. The app's persisted queue still carries the exact YouTube song ID
//! and cover URL, so WinGlance can fill the missing cover without guessing
//! from title/artist search results.
//!
//! This is the application's only network path. It runs only while the user
//! has `behavior.metrolist_cover_fallback` enabled (default `false`), either
//! through the Settings toggle or by editing `config.toml` (which needs a
//! restart). The SMTC worker seeds the setting at startup and applies live
//! Settings toggles through its control mailbox; while the setting is false
//! it reads no Metrolist files and sends no requests. The work runs on a
//! short-lived thread owned by the SMTC worker (see
//! `smtc::ListenerState::start_metrolist_cover`). This module only resolves the
//! current song and fetches its image; the worker applies the result if the
//! same track is still on the pill. Metrolist's state files are read-only,
//! URLs are limited to an exact HTTPS host allowlist, redirects are disabled,
//! and diagnostics never log track titles or artists.

use crate::events::SourceIdentity;
use serde::Deserialize;
use std::collections::HashMap;
use std::env;
use std::ffi::c_void;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_CONTENT_TYPE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::core::{Error as WindowsError, PCWSTR};

/// The SMTC source label Metrolist publishes. The fallback is scoped to this
/// single parser: every other source keeps its native artwork behavior.
pub(crate) const SOURCE_LABEL: &str = "Metrolist";

const STATE_FILE: &str = "persistentPlaybackState";
const POSITION_FILE: &str = "persistentPlaybackPosition";

/// A long queue is still far below this; the cap only bounds a hostile or
/// corrupted file before the parser allocates its structures.
const STATE_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The position checkpoint is a few hundred bytes at most.
const POSITION_MAX_BYTES: u64 = 64 * 1024;

/// Metrolist rewrites the playback state roughly half a second after its SMTC
/// track change becomes visible; a lookup started on that change can still see
/// the previous queue. The fetch thread re-reads the state for up to this long
/// (every read is capped and the thread stays short-lived) before reporting a
/// state-side failure, so the common race resolves in one lookup instead of a
/// worker retry. The step is short because the state file is small and the
/// first read almost always lands before the write; the metadata gate in
/// `fetch_cover` skips the re-parse when the file has not changed, so a fast
/// poll stays cheap even at the read cap.
const STATE_SETTLE_BUDGET: Duration = Duration::from_millis(1200);
const STATE_SETTLE_STEP: Duration = Duration::from_millis(20);

const MAX_URL_LEN: usize = 2048;
const MAX_COVER_BYTES: usize = 4 * 1024 * 1024;
const MIN_COVER_BYTES: usize = 64;
const HTTP_TIMEOUT_MS: i32 = 1500;
const USER_AGENT: &str = "WinGlance/1.0 (Metrolist cover fallback)";

/// Only these exact hosts are fetched. `yt3`/`lh3` serve the square album
/// covers Metrolist stores; `i.ytimg` is the deterministic video-ID fallback.
const COVER_HOSTS: [&str; 3] = ["yt3.googleusercontent.com", "lh3.googleusercontent.com", "i.ytimg.com"];

/// Whether an SMTC source is Metrolist. Compared against the bounded friendly
/// label, the only source attribute WinGlance retains.
pub(crate) fn is_metrolist(source: &SourceIdentity) -> bool {
    source.as_str().eq_ignore_ascii_case(SOURCE_LABEL)
}

/// Identity of one fallback lookup. Equality includes the keyed source
/// fingerprint, so two apps that publish the same label never share a cache
/// entry.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct CoverKey {
    pub(crate) source: SourceIdentity,
    pub(crate) title: String,
    pub(crate) artist: String,
}

impl CoverKey {
    pub(crate) fn new(source: &SourceIdentity, title: &str, artist: &str) -> Self {
        Self {
            source: source.clone(),
            title: title.to_owned(),
            artist: artist.to_owned(),
        }
    }
}

/// One lookup request, carried to the fetch thread.
#[derive(Clone, Debug)]
pub(crate) struct CoverQuery {
    pub(crate) key: CoverKey,
    pub(crate) duration_secs: Option<u64>,
}

/// A fetched cover plus the provenance the worker logs.
pub(crate) struct CoverArt {
    pub(crate) bytes: Arc<[u8]>,
    pub(crate) via: &'static str,
    pub(crate) host: &'static str,
}

/// A failed lookup. `reason` is a short greppable token; `detail` carries
/// numeric Windows errors or parser messages, never the image URL.
#[derive(Clone, Debug)]
pub(crate) struct CoverFailure {
    pub(crate) reason: &'static str,
    pub(crate) detail: Option<String>,
}

impl CoverFailure {
    fn new(reason: &'static str) -> Self {
        Self { reason, detail: None }
    }

    fn with_detail(reason: &'static str, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: Some(detail.into()),
        }
    }
}

/// One completed lookup plus its phase timings, all measured on the fetch
/// thread. `state` covers reading and matching the persisted files, `settle`
/// is the part of `state` spent waiting for a stale snapshot to be replaced,
/// `http` covers the network fetch, and `open` is the session-setup part of
/// `http` (including automatic proxy resolution). `prefetched` records that
/// the bytes came from the worker's one-entry-ahead cache instead of the
/// network.
pub(crate) struct CoverFetch {
    pub(crate) result: Result<CoverArt, CoverFailure>,
    pub(crate) state: Duration,
    pub(crate) settle: Duration,
    pub(crate) http: Duration,
    pub(crate) open: Duration,
    pub(crate) prefetched: bool,
}

pub(crate) struct CoverOutcome {
    pub(crate) query: CoverQuery,
    pub(crate) result: Result<CoverArt, CoverFailure>,
    /// Set just before the thread is spawned, so the worker can log the whole
    /// trigger-to-apply latency, including thread start and drain wait.
    pub(crate) started_at: Instant,
    pub(crate) state: Duration,
    pub(crate) settle: Duration,
    pub(crate) http: Duration,
    pub(crate) open: Duration,
    pub(crate) prefetched: bool,
}

/// One completed next-entry lookup. `key` is the stable prefetch key for the
/// entry (see `cover_key_for`); it is `None` whenever the lookup failed before
/// resolving the entry.
pub(crate) struct CoverPrefetch {
    pub(crate) key: Option<String>,
    pub(crate) result: Result<CoverArt, CoverFailure>,
    pub(crate) state: Duration,
    pub(crate) settle: Duration,
    pub(crate) http: Duration,
    pub(crate) open: Duration,
}

/// A prefetch result carried back to the worker with the identity that asked
/// for it, so a stale result cannot be mistaken for the current track's.
pub(crate) struct CoverPrefetchOutcome {
    /// Monotonic request id owned by the worker slot that spawned this fetch.
    pub(crate) generation: u64,
    pub(crate) query: CoverQuery,
    pub(crate) key: Option<String>,
    pub(crate) result: Result<CoverArt, CoverFailure>,
    pub(crate) started_at: Instant,
    pub(crate) state: Duration,
    pub(crate) settle: Duration,
    pub(crate) http: Duration,
    pub(crate) open: Duration,
}

/// A cheap identity for the persisted playback state: the last modification
/// time and length. Re-reading a multi-megabyte file is unnecessary while the
/// file has not changed, so the settle loop uses this stamp to skip the parse
/// between retries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct StateStamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn state_stamp(path: &Path) -> Option<StateStamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some(StateStamp {
        modified: metadata.modified().ok(),
        len: metadata.len(),
    })
}

/// Whether the settle loop should read the state again. The first attempt
/// always reads; later attempts read when the stamp changes. Missing metadata
/// falls back to reading, and the caller clears the stamp after a sharing
/// violation so an access failure is retried even when the file looks
/// unchanged.
fn state_changed(previous: Option<StateStamp>, current: Option<StateStamp>, attempted: bool) -> bool {
    !attempted || current.is_none() || previous != current
}

/// A state-side resolver's result plus the phase timings the worker logs.
struct Settled<T> {
    result: Result<T, CoverFailure>,
    state: Duration,
    settle: Duration,
}

/// Runs a state-side resolver on a short-lived fetch thread. The first read
/// always happens; later reads wait for the state file's stamp to change, and
/// the wait is capped by the settle budget. Both the fallback lookup and the
/// next-entry prefetch share this loop so their race behavior cannot drift.
fn settle_resolve<T>(resolve: impl Fn(&Path) -> Result<T, CoverFailure>) -> Settled<T> {
    let started = Instant::now();
    let mut settle = Duration::ZERO;
    let result = (|| {
        let dir = state_dir().ok_or_else(|| CoverFailure::new("state-missing"))?;
        let state_path = dir.join(STATE_FILE);
        let deadline = started + STATE_SETTLE_BUDGET;
        let mut last_stamp: Option<StateStamp> = None;
        let mut attempted = false;
        let mut last_failure: Option<CoverFailure> = None;
        loop {
            let stamp = state_stamp(&state_path);
            if state_changed(last_stamp, stamp, attempted) {
                attempted = true;
                last_stamp = stamp;
                match resolve(&dir) {
                    Ok(value) => return Ok(value),
                    Err(failure) if state_failure_is_retryable(failure.reason) => {
                        // A sharing violation is about access, not content:
                        // force the next attempt even if the stamp is unchanged.
                        if failure.reason == "state-unreadable" {
                            last_stamp = None;
                        }
                        last_failure = Some(failure);
                    }
                    Err(failure) => return Err(failure),
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(last_failure.unwrap_or_else(|| CoverFailure::new("state-missing")));
            }
            // A stale queue is the expected race: Metrolist is still writing
            // the snapshot this lookup started on.
            let step = STATE_SETTLE_STEP.min(deadline - now);
            std::thread::sleep(step);
            settle += step;
        }
    })();
    Settled {
        result,
        state: started.elapsed(),
        settle,
    }
}

/// Resolves the queue entry and fetches its image. Runs on the short-lived
/// fallback thread, never on the worker thread. When the next-entry prefetch
/// already downloaded this queue entry, its bytes are returned without a
/// network request.
pub(crate) fn fetch_cover(query: &CoverQuery, prefetched: &HashMap<String, Arc<[u8]>>) -> CoverFetch {
    let settled = settle_resolve(|dir| resolve_cover_from_dir(dir, query));
    let state = settled.state;
    let settle = settled.settle;
    let http_started = Instant::now();
    match settled.result {
        Ok(resolved) => {
            if let Some(bytes) = prefetched_bytes(prefetched, &resolved.key) {
                return CoverFetch {
                    result: Ok(CoverArt {
                        bytes,
                        via: resolved.request.via,
                        host: resolved.request.host,
                    }),
                    state,
                    settle,
                    http: Duration::ZERO,
                    open: Duration::ZERO,
                    prefetched: true,
                };
            }
            let (result, open) = match http_get(&resolved.request) {
                Ok(body) => (
                    Ok(CoverArt {
                        bytes: Arc::from(body.bytes),
                        via: resolved.request.via,
                        host: resolved.request.host,
                    }),
                    body.open,
                ),
                Err(failure) => (Err(failure), Duration::ZERO),
            };
            CoverFetch {
                result,
                state,
                settle,
                http: http_started.elapsed(),
                open,
                prefetched: false,
            }
        }
        Err(failure) => CoverFetch {
            result: Err(failure),
            state,
            settle,
            http: Duration::ZERO,
            open: Duration::ZERO,
            prefetched: false,
        },
    }
}

/// Resolves and fetches the cover for the queue entry after the one matched
/// by `query`. Runs on its own short-lived thread so the current track's
/// fallback never waits for it. A queue end or an ineligible next entry is a
/// normal miss, not an error worth retrying.
pub(crate) fn fetch_next_cover(query: &CoverQuery) -> CoverPrefetch {
    let settled = settle_resolve(|dir| resolve_next_from_dir(dir, query));
    let state = settled.state;
    let settle = settled.settle;
    match settled.result {
        Ok((key, request)) => {
            let http_started = Instant::now();
            let (result, open) = match http_get(&request) {
                Ok(body) => (
                    Ok(CoverArt {
                        bytes: Arc::from(body.bytes),
                        via: request.via,
                        host: request.host,
                    }),
                    body.open,
                ),
                Err(failure) => (Err(failure), Duration::ZERO),
            };
            CoverPrefetch {
                key: Some(key),
                result,
                state,
                settle,
                http: http_started.elapsed(),
                open,
            }
        }
        Err(failure) => CoverPrefetch {
            key: None,
            result: Err(failure),
            state,
            settle,
            http: Duration::ZERO,
            open: Duration::ZERO,
        },
    }
}

/// Cover bytes prefetched for this exact queue entry, when available. Both the
/// prefetch and the current-track lookup derive the key with `cover_key_for`,
/// so a display-name difference or an id-less thumbnail-only entry cannot miss.
fn prefetched_bytes(prefetched: &HashMap<String, Arc<[u8]>>, key: &str) -> Option<Arc<[u8]>> {
    prefetched.get(key).cloned()
}

/// State-side failures that a settle wait can clear: Metrolist may not have
/// replaced the snapshot yet (`no-match`, `no-song`) or may be mid-write
/// (`state-malformed`, `state-unreadable`, `state-missing`). Failures about
/// the song itself (`ineligible`, `no-cover-url`) are final.
fn state_failure_is_retryable(reason: &str) -> bool {
    matches!(
        reason,
        "no-match" | "no-song" | "state-missing" | "state-malformed" | "state-unreadable"
    )
}

/// Metrolist's Compose desktop runtime stores settings under the XDG config
/// directory, which on Windows is `%USERPROFILE%\.config` unless the user set
/// `XDG_CONFIG_HOME`.
fn state_dir() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))?;
    Some(base.join("metrolist").join("settings-blobs"))
}

fn read_capped(path: &Path, cap: u64) -> Result<Option<Vec<u8>>, CoverFailure> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(CoverFailure::with_detail("state-unreadable", error.to_string()));
        }
    };
    let too_large = |detail: String| CoverFailure::with_detail("state-too-large", detail);
    let size = file
        .metadata()
        .map_err(|error| CoverFailure::with_detail("state-unreadable", error.to_string()))?
        .len();
    if size > cap {
        return Err(too_large(format!("size={size} cap={cap}")));
    }
    // `take` bounds a file that grows between the metadata check and the read.
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| CoverFailure::with_detail("state-unreadable", error.to_string()))?;
    if bytes.len() as u64 > cap {
        return Err(too_large(format!("size={} cap={cap}", bytes.len())));
    }
    Ok(Some(bytes))
}

/// A matched queue entry plus its cover URL and stable prefetch key. The key
/// lets the fallback reuse cover bytes that a prefetch already downloaded.
#[derive(Debug)]
struct ResolvedCover {
    key: String,
    request: CoverRequest,
}

fn load_state(dir: &Path) -> Result<(PersistedState, Option<PersistedPosition>), CoverFailure> {
    let state_bytes =
        read_capped(&dir.join(STATE_FILE), STATE_MAX_BYTES)?.ok_or_else(|| CoverFailure::new("state-missing"))?;
    let state: PersistedState = serde_json::from_slice(&state_bytes)
        .map_err(|error| CoverFailure::with_detail("state-malformed", error.to_string()))?;
    // The position checkpoint is an optimization only: a missing, malformed
    // or oversized file leaves the state's own current index usable.
    let position = read_capped(&dir.join(POSITION_FILE), POSITION_MAX_BYTES)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<PersistedPosition>(&bytes).ok());
    Ok((state, position))
}

fn resolve_cover_from_dir(dir: &Path, query: &CoverQuery) -> Result<ResolvedCover, CoverFailure> {
    let (state, position) = load_state(dir)?;
    let queue = state
        .queue
        .as_ref()
        .ok_or_else(|| CoverFailure::new("state-malformed"))?;
    let song = select_song(queue, state.revision.as_deref(), position.as_ref(), query)?;
    let request = cover_url_for(song)?;
    let key = cover_key_for(song, &request);
    Ok(ResolvedCover { key, request })
}

fn resolve_next_from_dir(dir: &Path, query: &CoverQuery) -> Result<(String, CoverRequest), CoverFailure> {
    let (state, position) = load_state(dir)?;
    let queue = state
        .queue
        .as_ref()
        .ok_or_else(|| CoverFailure::new("state-malformed"))?;
    let next = next_song(queue, state.revision.as_deref(), position.as_ref(), query)?;
    let request = cover_url_for(next)?;
    let key = cover_key_for(next, &request);
    Ok((key, request))
}

/// The one stable cache key shared by the next-entry prefetch and the
/// current-track fallback: the validated video id when the entry has one,
/// otherwise the validated cover URL the request will fetch. Video ids and
/// URLs cannot collide, and both paths inspect the same queue entry, so they
/// always agree without depending on the announced title/artist.
fn cover_key_for(song: &PersistedSong, request: &CoverRequest) -> String {
    match song.id.as_deref().filter(|id| valid_video_id(id)) {
        Some(id) => id.to_owned(),
        None => format!("https://{}{}", request.host, request.path),
    }
}

fn select_song<'a>(
    queue: &'a PersistedQueue,
    revision: Option<&str>,
    position: Option<&PersistedPosition>,
    query: &CoverQuery,
) -> Result<&'a PersistedSong, CoverFailure> {
    if queue.songs.is_empty() {
        return Err(CoverFailure::new("no-song"));
    }
    for index in ordered_indices(queue, revision, position).into_iter().flatten() {
        if let Some(song) = song_at(queue, index)
            && song_matches(song, query)
        {
            return Ok(song);
        }
    }
    unique_queue_match(queue, query)
}

/// The queue entry that follows the current one in displayed order. Used only
/// for prefetch: when the matched entry has no reliable displayed position,
/// the next entry is unknowable, so the lookup returns `no-next` instead of
/// guessing.
fn next_song<'a>(
    queue: &'a PersistedQueue,
    revision: Option<&str>,
    position: Option<&PersistedPosition>,
    query: &CoverQuery,
) -> Result<&'a PersistedSong, CoverFailure> {
    if queue.songs.is_empty() {
        return Err(CoverFailure::new("no-song"));
    }
    for index in ordered_indices(queue, revision, position).into_iter().flatten() {
        if let Some(song) = song_at(queue, index)
            && song_matches(song, query)
        {
            return next_at(queue, index);
        }
    }
    // A queue edit or a stale checkpoint can leave both indices wrong. The
    // queue-wide match must then be unique; its displayed position decides
    // which entry follows it.
    let matched = unique_queue_match(queue, query)?;
    let index = displayed_index(queue, matched).ok_or_else(|| CoverFailure::new("no-next"))?;
    next_at(queue, index)
}

fn next_at(queue: &PersistedQueue, index: usize) -> Result<&PersistedSong, CoverFailure> {
    song_at(queue, index.saturating_add(1)).ok_or_else(|| CoverFailure::new("no-next"))
}

/// Candidate displayed indices in preference order. The checkpoint index is
/// preferred only when both files describe the same queue revision. A
/// mismatched checkpoint is tried last, after the state's own index, because a
/// queue edit can leave it pointing at the previous song; the identity match
/// is the final authority.
fn ordered_indices(
    queue: &PersistedQueue,
    revision: Option<&str>,
    position: Option<&PersistedPosition>,
) -> [Option<usize>; 3] {
    let position_index = position
        .and_then(|position| position.current_index)
        .and_then(|index| usize::try_from(index).ok());
    let state_index = queue.current_index.and_then(|index| usize::try_from(index).ok());
    let revision_matches = revision
        .zip(position.and_then(|position| position.revision.as_deref()))
        .is_some_and(|(state, checkpoint)| state == checkpoint);
    if revision_matches {
        [position_index, state_index, position_index]
    } else {
        [state_index, position_index, position_index]
    }
}

/// A queue-wide identity pass is safe only when the match is unique.
fn unique_queue_match<'a>(queue: &'a PersistedQueue, query: &CoverQuery) -> Result<&'a PersistedSong, CoverFailure> {
    let mut matches: Vec<&PersistedSong> = Vec::new();
    for song in &queue.songs {
        if song_matches(song, query) && !matches.iter().any(|seen| same_song(seen, song)) {
            matches.push(song);
        }
    }
    match matches.len() {
        0 => Err(CoverFailure::new("no-match")),
        1 => Ok(matches[0]),
        _ => Err(CoverFailure::new("ambiguous-match")),
    }
}

fn displayed_index(queue: &PersistedQueue, target: &PersistedSong) -> Option<usize> {
    (0..queue.original_indices.len()).find(|index| song_at(queue, *index).is_some_and(|song| same_song(song, target)))
}

fn song_at(queue: &PersistedQueue, index: usize) -> Option<&PersistedSong> {
    // Persisted layout: the displayed queue maps through `originalIndices`
    // (shuffle order) into `occurrences` (deduplicated songs). Every hop is
    // bounds-checked because the file is untrusted.
    let displayed = usize::try_from(*queue.original_indices.get(index)?).ok()?;
    let song_index = usize::try_from(*queue.occurrences.get(displayed)?).ok()?;
    queue.songs.get(song_index)
}

fn same_song(first: &PersistedSong, second: &PersistedSong) -> bool {
    match (first.id.as_deref(), second.id.as_deref()) {
        (Some(first), Some(second)) => first == second,
        _ => false,
    }
}

fn song_matches(song: &PersistedSong, query: &CoverQuery) -> bool {
    let title = song_title(song);
    if title.is_empty() {
        return false;
    }
    normalize(title) == normalize(&query.key.title)
        && artist_matches(song, &query.key.artist)
        && duration_matches(song, query.duration_secs)
}

fn song_title(song: &PersistedSong) -> &str {
    song.custom_title
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| song.title.as_deref().filter(|value| !value.trim().is_empty()))
        .unwrap_or("")
}

fn song_artists(song: &PersistedSong) -> Vec<String> {
    if let Some(custom) = song.custom_artist.as_deref().filter(|value| !value.trim().is_empty()) {
        return vec![custom.to_owned()];
    }
    song.artists
        .iter()
        .filter_map(|artist| artist.name.as_deref())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

fn artist_matches(song: &PersistedSong, smtc_artist: &str) -> bool {
    let names: Vec<String> = song_artists(song)
        .iter()
        .map(|value| normalize_artist(value))
        .filter(|value| !value.is_empty())
        .collect();
    if names.is_empty() {
        // The queue entry has no artist metadata; the title and (when both
        // sides report one) duration still gate the match.
        return true;
    }
    let target = normalize_artist(smtc_artist);
    // SMTC joins multiple artists with ", " or " & "; normalization turns any
    // such separator into a token break, so the joined form must be normalized
    // before the comparison instead of keeping its punctuation.
    let joined = normalize_artist(&names.join(", "));
    target == joined || names.contains(&target)
}

fn duration_matches(song: &PersistedSong, smtc_duration: Option<u64>) -> bool {
    // A missing, zero or non-finite duration on either side means "duration
    // unavailable" and does not veto an otherwise exact title/artist match.
    // Positive values are whole seconds; SMTC can round the same track down by
    // one. Two and a half seconds absorbs that without accepting a different
    // edit of the song.
    let Some(state) = song.duration.filter(|state| state.is_finite() && *state > 0.0) else {
        return true;
    };
    let Some(smtc) = smtc_duration.filter(|seconds| *seconds > 0) else {
        return true;
    };
    (state - smtc as f64).abs() <= 2.5
}

/// Lowercase, strip diacritic-adjacent punctuation and collapse separators.
/// Apostrophes, dashes and quotes vary between YouTube metadata and Windows;
/// mapping both to token breaks makes "Don't" and "Don’t" compare equal.
fn normalize(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut pending_space = false;
    for ch in value.chars() {
        let mapped = match ch {
            '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' | '\u{2032}' => '\'',
            '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{201f}' => '"',
            '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
            '\u{00a0}' | '\u{2007}' | '\u{202f}' => ' ',
            '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}' => continue,
            other => other,
        };
        if mapped.is_alphanumeric() {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            for lower in mapped.to_lowercase() {
                out.push(lower);
            }
        } else {
            pending_space = true;
        }
    }
    out
}

fn normalize_artist(value: &str) -> String {
    let normalized = normalize(value);
    // YouTube auto-generates "<artist> - Topic" channels. SMTC sometimes
    // reports the suffix, sometimes the clean artist, so remove it from both
    // sides. Keep the whole name when nothing precedes the suffix so a literal
    // artist named "Topic" still matches.
    match normalized.strip_suffix(" topic") {
        Some(stripped) if !stripped.is_empty() => stripped.to_owned(),
        _ => normalized,
    }
}

fn cover_url_for(song: &PersistedSong) -> Result<CoverRequest, CoverFailure> {
    if song.is_local || song.is_unavailable || song.podcast_id.as_deref().is_some_and(|id| !id.trim().is_empty()) {
        return Err(CoverFailure::new("ineligible"));
    }
    if let Some(thumbnail) = song.thumbnail.as_deref()
        && let Some((host, path)) = parse_cover_url(thumbnail)
        && !has_webp_extension(&path)
    {
        return Ok(CoverRequest {
            host,
            path: request_cover_path(host, path),
            via: "thumbnail",
        });
    }
    let id = song
        .id
        .as_deref()
        .filter(|id| valid_video_id(id))
        .ok_or_else(|| CoverFailure::new("no-cover-url"))?;
    Ok(CoverRequest {
        host: "i.ytimg.com",
        path: format!("/vi/{id}/mqdefault.jpg"),
        via: "video-id",
    })
}

/// Square edge requested for `yt3` thumbnails. Metrolist stores YouTube
/// channel/album thumbnails with a `=s0` (original) or oversized `=sN` size
/// suffix; originals can be 3000x3000 and are rejected by the artwork
/// decoder's `ART_MAX_DIM` cap. A 544px square decodes reliably and keeps the
/// HTTP body well below the fetch cap.
const THUMBNAIL_EDGE: u32 = 544;

/// Rewrites a `yt3.googleusercontent.com` thumbnail size suffix `=s0` or
/// `=sN` with `N > 544` to `=s544`, preserving any `-option` suffixes. Other
/// hosts and paths stay byte-identical.
fn request_cover_path(host: &str, path: String) -> String {
    if host != "yt3.googleusercontent.com" {
        return path;
    }
    let (prefix, segment) = match path.rfind('/') {
        Some(index) => (&path[..=index], &path[index + 1..]),
        None => ("", path.as_str()),
    };
    let Some(start) = segment.rfind("=s") else {
        return path;
    };
    let digits_start = start + 2;
    let digits_len = segment[digits_start..].bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return path;
    }
    let digits_end = digits_start + digits_len;
    if !matches!(segment.as_bytes().get(digits_end), None | Some(b'-')) {
        return path;
    }
    let Ok(size) = segment[digits_start..digits_end].parse::<u32>() else {
        return path;
    };
    if size != 0 && size <= THUMBNAIL_EDGE {
        return path;
    }
    format!(
        "{prefix}{}=s{THUMBNAIL_EDGE}{}",
        &segment[..start],
        &segment[digits_end..]
    )
}

/// The artwork decoder supports JPEG/PNG only (WebP intentionally renders as
/// a placeholder), and YouTube stores some music-video thumbnails only as
/// `vi_webp/....webp`. Those URLs must not be fetched: the deterministic
/// video-ID JPEG below is the same frame in a decodable format.
fn has_webp_extension(path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path);
    path.rsplit('.')
        .next()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("webp"))
}

fn parse_cover_url(url: &str) -> Option<(&'static str, String)> {
    if url.len() > MAX_URL_LEN {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let (authority, path_rest) = rest.split_once('/')?;
    let host = COVER_HOSTS.iter().copied().find(|host| *host == authority)?;
    if path_rest.is_empty() {
        return None;
    }
    let path = format!("/{path_rest}");
    if path.len() > MAX_URL_LEN {
        return None;
    }
    // Printable ASCII only: rejects whitespace, control characters and any
    // non-ASCII host/path smuggling. The exact host match above already
    // rejects userinfo, ports and lookalike domains.
    if !path.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
        return None;
    }
    if path.contains('#') || path.contains('\\') {
        return None;
    }
    if path.split('/').any(|segment| segment == "." || segment == "..") {
        return None;
    }
    Some((host, path))
}

fn valid_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // The handle is only ever closed from the thread that opened it.
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

struct HttpBody {
    bytes: Vec<u8>,
    /// Time spent opening the WinHTTP session, which includes automatic proxy
    /// resolution. The worker logs this to decide whether a long-lived session
    /// would save enough per fetch to justify its proxy-staleness risk.
    open: Duration,
}

fn http_get(request: &CoverRequest) -> Result<HttpBody, CoverFailure> {
    let agent = wide(USER_AGENT);
    let host = wide(request.host);
    let path = wide(&request.path);
    let verb = wide("GET");
    let redirect = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_le_bytes();

    let open_started = Instant::now();
    let session = unsafe {
        WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    let open = open_started.elapsed();
    if session.is_null() {
        return Err(CoverFailure::new("http-open"));
    }
    let session = WinHttpHandle(session);
    unsafe {
        WinHttpSetTimeouts(
            session.0,
            HTTP_TIMEOUT_MS,
            HTTP_TIMEOUT_MS,
            HTTP_TIMEOUT_MS,
            HTTP_TIMEOUT_MS,
        )
        .map_err(|error| http_error("http-open", error))?;
    }

    let connect = unsafe { WinHttpConnect(session.0, PCWSTR(host.as_ptr()), INTERNET_DEFAULT_HTTPS_PORT, 0) };
    if connect.is_null() {
        return Err(CoverFailure::new("http-connect"));
    }
    let connect = WinHttpHandle(connect);

    let request_handle = unsafe {
        WinHttpOpenRequest(
            connect.0,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    if request_handle.is_null() {
        return Err(CoverFailure::new("http-open"));
    }
    let request_handle = WinHttpHandle(request_handle);
    // `WINHTTP_OPTION_REDIRECT_POLICY` is only valid on a request handle.
    // Never follow a redirect: the allowlist covers the first hop, not an
    // arbitrary destination the CDN might name.
    unsafe {
        WinHttpSetOption(
            Some(request_handle.0 as *const c_void),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(redirect.as_slice()),
        )
        .map_err(|error| http_error("http-options", error))?;
    }

    unsafe {
        WinHttpSendRequest(request_handle.0, None, None, 0, 0, 0).map_err(|error| http_error("http-send", error))?;
        WinHttpReceiveResponse(request_handle.0, std::ptr::null_mut())
            .map_err(|error| http_error("http-receive", error))?;
    }

    let status = unsafe { query_status(request_handle.0)? };
    if status != 200 {
        return Err(CoverFailure::with_detail("http-status", format!("status={status}")));
    }
    let content_type = unsafe { query_content_type(request_handle.0) };
    if let Some(value) = content_type.as_deref()
        && !is_image_content_type(value)
    {
        let sanitized: String = value
            .chars()
            .filter(|ch| ch.is_ascii_graphic() || *ch == ' ')
            .take(48)
            .collect();
        return Err(CoverFailure::with_detail("content-type", sanitized));
    }

    let body = unsafe { read_body(request_handle.0)? };
    validate_image(&body, content_type.as_deref())?;
    Ok(HttpBody { bytes: body, open })
}

unsafe fn query_status(request: *mut c_void) -> Result<u32, CoverFailure> {
    let mut status = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut len,
            std::ptr::null_mut(),
        )
        .map_err(|error| http_error("http-status", error))?;
    }
    Ok(status)
}

unsafe fn query_content_type(request: *mut c_void) -> Option<String> {
    let mut len = 0u32;
    let _ = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CONTENT_TYPE,
            PCWSTR::null(),
            None,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if len == 0 {
        return None;
    }
    let mut buffer = vec![0u16; (len as usize).div_ceil(2)];
    let mut written = len;
    let result = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CONTENT_TYPE,
            PCWSTR::null(),
            Some(buffer.as_mut_ptr() as *mut c_void),
            &mut written,
            std::ptr::null_mut(),
        )
    };
    if result.is_err() {
        return None;
    }
    let units = (written as usize / 2).min(buffer.len());
    let value = String::from_utf16_lossy(&buffer[..units]);
    let value = value.trim_matches('\0').trim();
    (!value.is_empty()).then(|| value.to_owned())
}

unsafe fn read_body(request: *mut c_void) -> Result<Vec<u8>, CoverFailure> {
    let mut body = Vec::new();
    loop {
        let mut available = 0u32;
        unsafe {
            WinHttpQueryDataAvailable(request, &mut available).map_err(|error| http_error("http-read", error))?;
        }
        if available == 0 {
            break;
        }
        let available = available as usize;
        if body.len() + available > MAX_COVER_BYTES {
            return Err(CoverFailure::with_detail(
                "too-large",
                format!("bytes>{MAX_COVER_BYTES}"),
            ));
        }
        let start = body.len();
        body.resize(start + available, 0);
        let mut read = 0u32;
        unsafe {
            WinHttpReadData(
                request,
                body[start..].as_mut_ptr() as *mut c_void,
                available as u32,
                &mut read,
            )
            .map_err(|error| http_error("http-read", error))?;
        }
        body.truncate(start + read as usize);
        if read == 0 {
            break;
        }
    }
    if body.is_empty() {
        return Err(CoverFailure::new("empty"));
    }
    Ok(body)
}

fn is_image_content_type(value: &str) -> bool {
    let media = value.split(';').next().unwrap_or("").trim();
    media.eq_ignore_ascii_case("image/jpeg")
        || media.eq_ignore_ascii_case("image/jpg")
        || media.eq_ignore_ascii_case("image/png")
}

fn validate_image(bytes: &[u8], content_type: Option<&str>) -> Result<(), CoverFailure> {
    if bytes.len() < MIN_COVER_BYTES {
        return Err(CoverFailure::with_detail("empty", format!("bytes={}", bytes.len())));
    }
    if bytes.len() > MAX_COVER_BYTES {
        return Err(CoverFailure::with_detail("too-large", format!("bytes={}", bytes.len())));
    }
    let jpeg = bytes.starts_with(&[0xff, 0xd8, 0xff]);
    let png = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    if !jpeg && !png {
        return Err(CoverFailure::new("invalid-image"));
    }
    if let Some(content_type) = content_type {
        let media = content_type.split(';').next().unwrap_or("").trim();
        let matches = if jpeg {
            media.eq_ignore_ascii_case("image/jpeg") || media.eq_ignore_ascii_case("image/jpg")
        } else {
            media.eq_ignore_ascii_case("image/png")
        };
        if !matches {
            return Err(CoverFailure::new("content-type"));
        }
    }
    Ok(())
}

fn http_error(reason: &'static str, error: WindowsError) -> CoverFailure {
    let code = error.code().0;
    if code as u32 == 12002 {
        CoverFailure::with_detail("timeout", format!("code={code}"))
    } else {
        CoverFailure::with_detail(reason, format!("code={code}"))
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> SourceIdentity {
        SourceIdentity::for_test("Metrolist")
    }

    fn query(title: &str, artist: &str, duration_secs: Option<u64>) -> CoverQuery {
        CoverQuery {
            key: CoverKey::new(&source(), title, artist),
            duration_secs,
        }
    }

    fn song(id: &str, title: &str, artist: &str, thumbnail: Option<&str>, duration: Option<f64>) -> PersistedSong {
        PersistedSong {
            id: Some(id.to_owned()),
            title: Some(title.to_owned()),
            thumbnail: thumbnail.map(str::to_owned),
            artists: vec![PersistedArtist {
                name: Some(artist.to_owned()),
            }],
            duration,
            is_local: false,
            podcast_id: None,
            is_unavailable: false,
            custom_title: None,
            custom_artist: None,
        }
    }

    fn queue(
        songs: Vec<PersistedSong>,
        occurrences: Vec<i64>,
        original_indices: Vec<i64>,
        current_index: Option<i64>,
    ) -> PersistedQueue {
        PersistedQueue {
            songs,
            occurrences,
            original_indices,
            current_index,
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("wgl-metrolist-cover-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn queue_mapping_uses_the_displayed_index_through_both_tables() {
        let songs = vec![
            song("AAAAAAAAAAA", "A", "Artist A", None, Some(100.0)),
            song("BBBBBBBBBBB", "B", "Artist B", None, Some(100.0)),
            song("CCCCCCCCCCC", "C", "Artist C", None, Some(100.0)),
        ];
        // Displayed index 1 -> originalIndices[1] == 2 -> occurrences[2] == 1
        // -> songs[1] (B).
        let queue = queue(songs, vec![2, 0, 1], vec![1, 2, 0], Some(1));
        let matched = select_song(&queue, None, None, &query("B", "Artist B", Some(100))).unwrap();
        assert_eq!(matched.id.as_deref(), Some("BBBBBBBBBBB"));
    }

    #[test]
    fn out_of_bounds_indices_fall_back_to_a_unique_queue_match() {
        let songs = vec![song("AAAAAAAAAAA", "A", "Artist A", None, Some(100.0))];
        let queue = queue(songs, vec![99], vec![0], Some(0));
        let matched = select_song(&queue, None, None, &query("A", "Artist A", Some(100))).unwrap();
        assert_eq!(matched.id.as_deref(), Some("AAAAAAAAAAA"));
    }

    #[test]
    fn queue_wide_unique_match_recovers_from_a_stale_index() {
        let songs = vec![
            song("AAAAAAAAAAA", "A", "Artist A", None, Some(100.0)),
            song("BBBBBBBBBBB", "B", "Artist B", None, Some(200.0)),
        ];
        let queue = queue(songs, vec![0, 1], vec![0, 1], Some(0));
        let matched = select_song(&queue, None, None, &query("B", "Artist B", Some(200))).unwrap();
        assert_eq!(matched.id.as_deref(), Some("BBBBBBBBBBB"));
    }

    #[test]
    fn ambiguous_queue_wide_match_refuses_to_guess() {
        let songs = vec![
            song("AAAAAAAAAAA", "Same", "Artist", None, Some(100.0)),
            song("BBBBBBBBBBB", "Same", "Artist", None, Some(100.0)),
            song("CCCCCCCCCCC", "Other", "Artist", None, Some(100.0)),
        ];
        let queue = queue(songs, vec![0, 1, 2], vec![0, 1, 2], Some(2));
        let failure = select_song(&queue, None, None, &query("Same", "Artist", Some(100))).unwrap_err();
        assert_eq!(failure.reason, "ambiguous-match");
    }

    #[test]
    fn negative_indices_are_tolerated_and_fall_back_to_a_unique_match() {
        let songs = vec![song("AAAAAAAAAAA", "A", "Artist A", None, Some(100.0))];
        let queue = queue(songs, vec![-1], vec![0], Some(-1));
        let matched = select_song(&queue, None, None, &query("A", "Artist A", Some(100))).unwrap();
        assert_eq!(matched.id.as_deref(), Some("AAAAAAAAAAA"));
    }

    #[test]
    fn null_duration_and_negative_index_deserialize() {
        let queue: PersistedQueue = serde_json::from_str(
            r#"{
                "songs": [{
                    "id": "AAAAAAAAAAA",
                    "title": "A",
                    "artists": [{"name": "Artist A"}],
                    "duration": null
                }],
                "occurrences": [0],
                "originalIndices": [0],
                "currentIndex": -1
            }"#,
        )
        .unwrap();
        assert_eq!(queue.current_index, Some(-1));
        assert!(queue.songs[0].duration.is_none());
    }

    #[test]
    fn matching_tolerates_topic_suffix_curly_apostrophes_and_null_duration() {
        let songs = vec![song(
            "gEWwbSVLAVA",
            "When You\u{2019}re Young",
            "Clara Mae - Topic",
            None,
            None,
        )];
        let queue = queue(songs, vec![0], vec![0], Some(0));
        let matched = select_song(&queue, None, None, &query("When You're Young", "Clara Mae", Some(164))).unwrap();
        assert_eq!(matched.id.as_deref(), Some("gEWwbSVLAVA"));
    }

    #[test]
    fn one_word_topic_channel_strips_suffix_but_literal_topic_artist_survives() {
        assert_eq!(normalize_artist("Adele - Topic"), "adele");
        assert_eq!(normalize_artist("Adele"), "adele");
        assert_eq!(normalize_artist("Topic"), "topic");

        let channel = vec![song("AAAAAAAAAAA", "Hello", "Adele - Topic", None, Some(295.0))];
        let channel_queue = queue(channel, vec![0], vec![0], Some(0));
        let matched = select_song(&channel_queue, None, None, &query("Hello", "Adele", Some(295))).unwrap();
        assert_eq!(matched.id.as_deref(), Some("AAAAAAAAAAA"));

        let literal = vec![song("BBBBBBBBBBB", "Song", "Topic", None, Some(100.0))];
        let literal_queue = queue(literal, vec![0], vec![0], Some(0));
        let matched = select_song(&literal_queue, None, None, &query("Song", "Topic", Some(100))).unwrap();
        assert_eq!(matched.id.as_deref(), Some("BBBBBBBBBBB"));
    }

    #[test]
    fn duration_beyond_tolerance_rejects_a_different_edit() {
        let songs = vec![song("AAAAAAAAAAA", "Song", "Artist", None, Some(200.0))];
        let queue = queue(songs, vec![0], vec![0], Some(0));
        let failure = select_song(&queue, None, None, &query("Song", "Artist", Some(150))).unwrap_err();
        assert_eq!(failure.reason, "no-match");
    }

    #[test]
    fn duration_matching_treats_zero_or_missing_on_either_side_as_unavailable() {
        for state in [None, Some(0.0), Some(-1.0), Some(f64::NAN)] {
            assert!(
                duration_matches(&song("AAAAAAAAAAA", "Song", "Artist", None, state), Some(100)),
                "state duration {state:?} must not veto"
            );
        }
        let state = song("AAAAAAAAAAA", "Song", "Artist", None, Some(100.0));
        assert!(duration_matches(&state, None));
        assert!(duration_matches(&state, Some(0)));
        assert!(duration_matches(&state, Some(98)));
        assert!(duration_matches(&state, Some(102)));
        assert!(!duration_matches(&state, Some(97)));
        assert!(!duration_matches(&state, Some(103)));
        let boundary = song("AAAAAAAAAAA", "Song", "Artist", None, Some(102.5));
        assert!(duration_matches(&boundary, Some(100)));
        assert!(!duration_matches(&boundary, Some(99)));
    }

    #[test]
    fn multi_artist_smtc_strings_match_after_normalization() {
        // Live shape: the queue stores one artist object per name, while SMTC
        // joins them with ", ". Normalization strips the separator, so the
        // joined form must be compared after the same normalization.
        let mut entry = song("230sI_WxO7Y", "Try Everything", "Shakira", None, Some(197.0));
        entry.artists.push(PersistedArtist {
            name: Some("Disney".to_owned()),
        });
        let queue = queue(
            vec![
                entry,
                song(
                    "Iz6cSqRL98M",
                    "Stay (If You Wanna Dance)",
                    "Myles Smith",
                    None,
                    Some(186.0),
                ),
            ],
            vec![0, 1],
            vec![0, 1],
            Some(0),
        );
        let matched = select_song(
            &queue,
            None,
            None,
            &query("Try Everything", "Shakira, Disney", Some(196)),
        )
        .unwrap();
        assert_eq!(matched.id.as_deref(), Some("230sI_WxO7Y"));
        let ampersand = query("Try Everything", "Shakira & Disney", Some(196));
        assert_eq!(
            next_song(&queue, None, None, &ampersand).unwrap().id.as_deref(),
            Some("Iz6cSqRL98M")
        );
    }

    #[test]
    fn custom_title_and_artist_override_the_original_values() {
        let mut entry = song("AAAAAAAAAAA", "Original", "Original Artist", None, Some(100.0));
        entry.custom_title = Some("Custom".to_owned());
        entry.custom_artist = Some("Custom Artist".to_owned());
        let queue = queue(vec![entry], vec![0], vec![0], Some(0));
        let matched = select_song(&queue, None, None, &query("Custom", "Custom Artist", Some(100))).unwrap();
        assert_eq!(matched.id.as_deref(), Some("AAAAAAAAAAA"));
    }

    #[test]
    fn position_checkpoint_wins_only_when_its_revision_matches() {
        let songs = vec![
            song("AAAAAAAAAAA", "A", "Artist A", None, Some(100.0)),
            song("BBBBBBBBBBB", "B", "Artist B", None, Some(100.0)),
        ];
        let queue = queue(songs, vec![0, 1], vec![0, 1], Some(0));
        let matching = PersistedPosition {
            revision: Some("rev".to_owned()),
            current_index: Some(1),
        };
        let matched = select_song(&queue, Some("rev"), Some(&matching), &query("B", "Artist B", Some(100))).unwrap();
        assert_eq!(matched.id.as_deref(), Some("BBBBBBBBBBB"));

        // A checkpoint from an older queue revision must not override the
        // state index; the identity match picks the state song.
        let stale = PersistedPosition {
            revision: Some("old".to_owned()),
            current_index: Some(1),
        };
        let matched = select_song(&queue, Some("rev"), Some(&stale), &query("A", "Artist A", Some(100))).unwrap();
        assert_eq!(matched.id.as_deref(), Some("AAAAAAAAAAA"));
    }

    #[test]
    fn cover_url_policy_accepts_only_the_allowlisted_hosts() {
        for host in COVER_HOSTS {
            let url = format!("https://{host}/cover=w544-h544");
            let (parsed_host, path) = parse_cover_url(&url).unwrap();
            assert_eq!(parsed_host, host);
            assert_eq!(path, "/cover=w544-h544");
        }
    }

    #[test]
    fn cover_url_policy_rejects_traps() {
        for url in [
            "http://yt3.googleusercontent.com/cover",
            "https://yt3.googleusercontent.com.evil.example/cover",
            "https://evil.example/yt3.googleusercontent.com/cover",
            "https://user@yt3.googleusercontent.com/cover",
            "https://yt3.googleusercontent.com:443/cover",
            "https://yt3.googleusercontent.com/cover#fragment",
            "https://yt3.googleusercontent.com/../secret",
            "https://yt3.googleusercontent.com/cover with space",
            "https://yt3.googleusercontent.com/cöver",
        ] {
            assert!(parse_cover_url(url).is_none(), "accepted {url}");
        }
    }

    #[test]
    fn invalid_thumbnail_falls_back_to_the_video_id_url() {
        let entry = song(
            "sWMk8dwljFU",
            "Shake It Off",
            "Taylor Swift",
            Some("http://evil.example/cover.jpg"),
            Some(219.0),
        );
        let request = cover_url_for(&entry).unwrap();
        assert_eq!(request.host, "i.ytimg.com");
        assert_eq!(request.path, "/vi/sWMk8dwljFU/mqdefault.jpg");
        assert_eq!(request.via, "video-id");
    }

    #[test]
    fn webp_thumbnail_uses_the_video_id_jpeg_instead_of_failing() {
        let entry = song(
            "sWMk8dwljFU",
            "Shake It Off",
            "Taylor Swift - Topic",
            Some("https://i.ytimg.com/vi_webp/sWMk8dwljFU/maxresdefault.webp"),
            Some(219.0),
        );
        let request = cover_url_for(&entry).unwrap();
        assert_eq!(request.host, "i.ytimg.com");
        assert_eq!(request.path, "/vi/sWMk8dwljFU/mqdefault.jpg");
        assert_eq!(request.via, "video-id");
    }

    #[test]
    fn stored_thumbnail_wins_over_the_video_id_fallback() {
        let entry = song(
            "sWMk8dwljFU",
            "Shake It Off",
            "Taylor Swift",
            Some("https://yt3.googleusercontent.com/GcrDhHXqrPm4BjS=w544-h544-l90-rj"),
            Some(219.0),
        );
        let request = cover_url_for(&entry).unwrap();
        assert_eq!(request.host, "yt3.googleusercontent.com");
        assert_eq!(request.path, "/GcrDhHXqrPm4BjS=w544-h544-l90-rj");
        assert_eq!(request.via, "thumbnail");
    }

    #[test]
    fn yt3_thumbnail_size_is_clamped_to_the_decoder_friendly_edge() {
        // `=s0` asks YouTube for the original (often 3000x3000), and any
        // `=sN` above 544 would also be oversized; both become `=s544`,
        // preserving the `-option` suffixes. Smaller sizes and `=w` forms
        // are already bounded and stay untouched.
        for (thumbnail, expected) in [
            (
                "https://yt3.googleusercontent.com/GcrDhHXqrPm4BjS=s0",
                "/GcrDhHXqrPm4BjS=s544",
            ),
            (
                "https://yt3.googleusercontent.com/GcrDhHXqrPm4BjS=s0-l90-rj",
                "/GcrDhHXqrPm4BjS=s544-l90-rj",
            ),
            (
                "https://yt3.googleusercontent.com/GcrDhHXqrPm4BjS=s3000-c-k-c0x00ffffff-no-rj",
                "/GcrDhHXqrPm4BjS=s544-c-k-c0x00ffffff-no-rj",
            ),
            (
                "https://yt3.googleusercontent.com/GcrDhHXqrPm4BjS=s544",
                "/GcrDhHXqrPm4BjS=s544",
            ),
            (
                "https://yt3.googleusercontent.com/GcrDhHXqrPm4BjS=s200",
                "/GcrDhHXqrPm4BjS=s200",
            ),
            (
                "https://yt3.googleusercontent.com/GcrDhHXqrPm4BjS=w544-h544-l90-rj",
                "/GcrDhHXqrPm4BjS=w544-h544-l90-rj",
            ),
        ] {
            let entry = song("sWMk8dwljFU", "Song", "Artist", Some(thumbnail), Some(100.0));
            let request = cover_url_for(&entry).unwrap();
            assert_eq!(request.host, "yt3.googleusercontent.com");
            assert_eq!(request.path, expected, "thumbnail {thumbnail}");
        }

        // The rewrite is scoped to yt3: other allowlisted hosts keep their
        // exact thumbnail path.
        for (thumbnail, host, expected) in [
            (
                "https://lh3.googleusercontent.com/cover=s0",
                "lh3.googleusercontent.com",
                "/cover=s0",
            ),
            (
                "https://i.ytimg.com/vi/sWMk8dwljFU/s0.jpg",
                "i.ytimg.com",
                "/vi/sWMk8dwljFU/s0.jpg",
            ),
        ] {
            let entry = song("sWMk8dwljFU", "Song", "Artist", Some(thumbnail), Some(100.0));
            let request = cover_url_for(&entry).unwrap();
            assert_eq!(request.host, host);
            assert_eq!(request.path, expected);
        }
    }

    #[test]
    fn ineligible_and_malformed_songs_get_no_cover() {
        let mut local = song("sWMk8dwljFU", "Shake It Off", "Taylor Swift", None, Some(219.0));
        local.is_local = true;
        assert_eq!(cover_url_for(&local).unwrap_err().reason, "ineligible");

        let mut podcast = song("sWMk8dwljFU", "Episode", "Host", None, Some(219.0));
        podcast.podcast_id = Some("podcast".to_owned());
        assert_eq!(cover_url_for(&podcast).unwrap_err().reason, "ineligible");

        let bad_id = song("too-short", "Song", "Artist", None, Some(100.0));
        assert_eq!(cover_url_for(&bad_id).unwrap_err().reason, "no-cover-url");
    }

    #[test]
    fn image_validation_accepts_jpeg_and_png_magic_only() {
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0];
        jpeg.resize(MIN_COVER_BYTES, 0);
        assert!(validate_image(&jpeg, Some("image/jpeg; charset=binary")).is_ok());
        assert!(validate_image(&jpeg, None).is_ok());
        assert_eq!(
            validate_image(&jpeg, Some("image/png")).unwrap_err().reason,
            "content-type"
        );

        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.resize(MIN_COVER_BYTES, 0);
        assert!(validate_image(&png, Some("image/png")).is_ok());

        let mut html = b"<html>".to_vec();
        html.resize(MIN_COVER_BYTES, b' ');
        assert_eq!(validate_image(&html, None).unwrap_err().reason, "invalid-image");
    }

    #[test]
    fn capped_reads_refuse_oversized_files() {
        let dir = TempDir::new("capped");
        let path = dir.0.join("file");
        std::fs::write(&path, [0u8; 10]).unwrap();
        assert!(read_capped(&path, 10).unwrap().is_some());
        assert_eq!(read_capped(&path, 9).unwrap_err().reason, "state-too-large");
        assert!(read_capped(&dir.0.join("missing"), 10).unwrap().is_none());
    }

    #[test]
    fn resolve_reads_the_queue_and_position_files_from_disk() {
        let dir = TempDir::new("disk");
        let state = serde_json::json!({
            "queue": {
                "songs": [
                    {
                        "id": "sWMk8dwljFU",
                        "title": "Shake It Off",
                        "artists": [{"id": "UC", "name": "Taylor Swift"}],
                        "album": {"id": "MPR", "name": "1989 (Deluxe)"},
                        "duration": 219,
                        "thumbnail": "https://yt3.googleusercontent.com/GcrDhHXqrPm4BjS=w544-h544-l90-rj",
                        "isLocal": false,
                        "podcastId": null
                    },
                    {
                        "id": "othervideo1",
                        "title": "Other",
                        "artists": [{"name": "Other Artist"}],
                        "duration": 100,
                        "thumbnail": "https://i.ytimg.com/vi/othervideo1/maxresdefault.jpg"
                    }
                ],
                "occurrences": [0, 1],
                "originalIndices": [0, 1],
                "currentIndex": 0
            },
            "revision": "rev-1"
        });
        std::fs::write(dir.0.join(STATE_FILE), serde_json::to_vec(&state).unwrap()).unwrap();
        let position = serde_json::json!({
            "revision": "rev-1",
            "currentIndex": 1
        });
        std::fs::write(dir.0.join(POSITION_FILE), serde_json::to_vec(&position).unwrap()).unwrap();

        // The checkpoint points at "Other"; its revision matches, so it is
        // tried first, fails the identity check, and the state index then
        // resolves "Shake It Off".
        let resolved = resolve_cover_from_dir(&dir.0, &query("Shake It Off", "Taylor Swift", Some(218))).unwrap();
        assert_eq!(resolved.key, "sWMk8dwljFU");
        assert_eq!(resolved.request.host, "yt3.googleusercontent.com");
        assert_eq!(resolved.request.via, "thumbnail");
    }

    #[test]
    fn next_song_follows_the_displayed_queue_order() {
        let songs = vec![
            song("AAAAAAAAAAA", "A", "Artist A", None, Some(100.0)),
            song("BBBBBBBBBBB", "B", "Artist B", None, Some(100.0)),
            song("CCCCCCCCCCC", "C", "Artist C", None, Some(100.0)),
        ];
        // Displayed order: C (index 0), A (index 1), B (index 2).
        let queue = queue(songs, vec![0, 1, 2], vec![2, 0, 1], Some(1));
        let next = next_song(&queue, None, None, &query("A", "Artist A", Some(100))).unwrap();
        assert_eq!(next.id.as_deref(), Some("BBBBBBBBBBB"));
        let end = next_song(&queue, None, None, &query("B", "Artist B", Some(100))).unwrap_err();
        assert_eq!(end.reason, "no-next");
    }

    #[test]
    fn next_song_recovers_through_a_unique_queue_wide_match() {
        let songs = vec![
            song("AAAAAAAAAAA", "A", "Artist A", None, Some(100.0)),
            song("BBBBBBBBBBB", "B", "Artist B", None, Some(100.0)),
            song("CCCCCCCCCCC", "C", "Artist C", None, Some(100.0)),
        ];
        // currentIndex still names A, but the matching track is B at
        // displayed index 1, so the entry after it is C.
        let queue = queue(songs, vec![0, 1, 2], vec![0, 1, 2], Some(0));
        let next = next_song(&queue, None, None, &query("B", "Artist B", Some(100))).unwrap();
        assert_eq!(next.id.as_deref(), Some("CCCCCCCCCCC"));
    }

    #[test]
    fn resolve_next_reads_the_next_song_and_its_cover_url() {
        let dir = TempDir::new("next");
        let state = serde_json::json!({
            "queue": {
                "songs": [
                    {
                        "id": "sWMk8dwljFU",
                        "title": "Shake It Off",
                        "artists": [{"name": "Taylor Swift"}],
                        "duration": 219,
                        "thumbnail": "https://yt3.googleusercontent.com/GcrDhHXqrPm4BjS=w544-h544-l90-rj"
                    },
                    {
                        "id": "othervideo1",
                        "title": "Other",
                        "artists": [{"name": "Other Artist"}],
                        "duration": 100,
                        "thumbnail": "https://i.ytimg.com/vi/othervideo1/maxresdefault.jpg"
                    }
                ],
                "occurrences": [0, 1],
                "originalIndices": [0, 1],
                "currentIndex": 0
            }
        });
        std::fs::write(dir.0.join(STATE_FILE), serde_json::to_vec(&state).unwrap()).unwrap();

        let (key, request) = resolve_next_from_dir(&dir.0, &query("Shake It Off", "Taylor Swift", Some(219))).unwrap();
        assert_eq!(key, "othervideo1");
        assert_eq!(request.host, "i.ytimg.com");
        assert_eq!(request.path, "/vi/othervideo1/maxresdefault.jpg");
        assert_eq!(request.via, "thumbnail");

        let end = resolve_next_from_dir(&dir.0, &query("Other", "Other Artist", Some(100))).unwrap_err();
        assert_eq!(end.reason, "no-next");
    }

    #[test]
    fn resolve_next_supports_a_thumbnail_only_entry_with_one_shared_key() {
        let dir = TempDir::new("next-thumbnail-only");
        let thumbnail = "https://yt3.googleusercontent.com/GcrDhHXqrPm4BjS=w544-h544-l90-rj";
        let state = serde_json::json!({
            "queue": {
                "songs": [
                    {
                        "id": "sWMk8dwljFU",
                        "title": "Shake It Off",
                        "artists": [{"name": "Taylor Swift"}],
                        "duration": 219
                    },
                    {
                        "id": "too-short",
                        "title": "Broken ID",
                        "artists": [{"name": "Other Artist"}],
                        "duration": 100,
                        "thumbnail": thumbnail
                    }
                ],
                "occurrences": [0, 1],
                "originalIndices": [0, 1],
                "currentIndex": 0
            }
        });
        std::fs::write(dir.0.join(STATE_FILE), serde_json::to_vec(&state).unwrap()).unwrap();

        let (next_key, request) =
            resolve_next_from_dir(&dir.0, &query("Shake It Off", "Taylor Swift", Some(219))).unwrap();
        assert_eq!(request.host, "yt3.googleusercontent.com");
        assert_eq!(request.via, "thumbnail");
        assert_eq!(next_key, thumbnail);

        // The current-track lookup for that same entry derives the identical
        // key, so prefetched bytes are reusable despite the invalid id.
        let resolved = resolve_cover_from_dir(&dir.0, &query("Broken ID", "Other Artist", Some(100))).unwrap();
        assert_eq!(resolved.key, next_key);
        assert_eq!(resolved.request.host, request.host);
        assert_eq!(resolved.request.path, request.path);
    }

    #[test]
    fn resolve_next_rejects_an_entry_without_a_valid_id_or_thumbnail() {
        let dir = TempDir::new("next-id");
        let state = serde_json::json!({
            "queue": {
                "songs": [
                    {
                        "id": "sWMk8dwljFU",
                        "title": "Shake It Off",
                        "artists": [{"name": "Taylor Swift"}],
                        "duration": 219
                    },
                    {
                        "id": "too-short",
                        "title": "Broken",
                        "artists": [{"name": "Other Artist"}],
                        "duration": 100
                    }
                ],
                "occurrences": [0, 1],
                "originalIndices": [0, 1],
                "currentIndex": 0
            }
        });
        std::fs::write(dir.0.join(STATE_FILE), serde_json::to_vec(&state).unwrap()).unwrap();

        let failure = resolve_next_from_dir(&dir.0, &query("Shake It Off", "Taylor Swift", Some(219))).unwrap_err();
        assert_eq!(failure.reason, "no-cover-url");
    }

    #[test]
    fn prefetched_bytes_hit_the_shared_id_or_url_key() {
        let mut prefetched = HashMap::new();
        let bytes: Arc<[u8]> = Arc::from(&[1u8, 2, 3][..]);
        let url = "https://yt3.googleusercontent.com/GcrDhHXqrPm4BjS=w544-h544-l90-rj";
        prefetched.insert("BBBBBBBBBBB".to_owned(), bytes.clone());
        prefetched.insert(url.to_owned(), bytes.clone());
        assert_eq!(
            prefetched_bytes(&prefetched, "BBBBBBBBBBB").as_deref(),
            Some(&bytes[..])
        );
        assert_eq!(prefetched_bytes(&prefetched, url).as_deref(), Some(&bytes[..]));
        assert!(prefetched_bytes(&prefetched, "AAAAAAAAAAA").is_none());
        assert!(prefetched_bytes(&prefetched, "https://i.ytimg.com/vi/AAAAAAAAAAA/mqdefault.jpg").is_none());
    }

    #[test]
    fn malformed_state_reports_a_reason() {
        let dir = TempDir::new("malformed");
        std::fs::write(dir.0.join(STATE_FILE), b"{not json").unwrap();
        let failure = resolve_cover_from_dir(&dir.0, &query("Song", "Artist", None)).unwrap_err();
        assert_eq!(failure.reason, "state-malformed");
    }

    #[test]
    fn missing_state_reports_a_reason() {
        let dir = TempDir::new("missing");
        let failure = resolve_cover_from_dir(&dir.0, &query("Song", "Artist", None)).unwrap_err();
        assert_eq!(failure.reason, "state-missing");
    }

    #[test]
    fn only_state_side_failures_wait_for_a_settle() {
        for reason in [
            "no-match",
            "no-song",
            "state-missing",
            "state-malformed",
            "state-unreadable",
        ] {
            assert!(state_failure_is_retryable(reason), "{reason}");
        }
        for reason in ["ineligible", "no-cover-url", "ambiguous-match", "state-too-large"] {
            assert!(!state_failure_is_retryable(reason), "{reason}");
        }
    }

    #[test]
    fn state_stamp_gate_rereads_only_after_a_change() {
        let stamp = StateStamp {
            modified: Some(SystemTime::UNIX_EPOCH),
            len: 10,
        };
        assert!(state_changed(None, Some(stamp), false), "first attempt");
        assert!(!state_changed(Some(stamp), Some(stamp), true), "unchanged");
        assert!(
            state_changed(Some(stamp), Some(StateStamp { len: 11, ..stamp }), true),
            "length changed"
        );
        assert!(
            state_changed(
                Some(stamp),
                Some(StateStamp {
                    modified: Some(SystemTime::UNIX_EPOCH + Duration::from_millis(1)),
                    ..stamp
                }),
                true
            ),
            "mtime changed"
        );
        assert!(state_changed(Some(stamp), None, true), "metadata lost");
        assert!(state_changed(None, Some(stamp), true), "metadata returned");
    }

    #[test]
    fn state_settle_step_keeps_the_retry_count_bounded() {
        assert!(STATE_SETTLE_STEP > Duration::ZERO);
        let retries = STATE_SETTLE_BUDGET.as_millis() / STATE_SETTLE_STEP.as_millis();
        assert!((10..=120).contains(&retries), "settle retries per lookup: {retries}");
    }
}

#[derive(Debug, Deserialize)]
struct PersistedState {
    #[serde(default)]
    queue: Option<PersistedQueue>,
    #[serde(default)]
    revision: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedQueue {
    #[serde(default)]
    songs: Vec<PersistedSong>,
    /// Displayed-index -> distinct-song-index.
    #[serde(default)]
    occurrences: Vec<i64>,
    /// Shuffle-position -> displayed-index.
    #[serde(default)]
    original_indices: Vec<i64>,
    #[serde(default)]
    current_index: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPosition {
    #[serde(default)]
    revision: Option<String>,
    #[serde(default)]
    current_index: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedSong {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    artists: Vec<PersistedArtist>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    is_local: bool,
    #[serde(default)]
    podcast_id: Option<String>,
    #[serde(default)]
    is_unavailable: bool,
    #[serde(default)]
    custom_title: Option<String>,
    #[serde(default)]
    custom_artist: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PersistedArtist {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug)]
struct CoverRequest {
    host: &'static str,
    path: String,
    via: &'static str,
}
