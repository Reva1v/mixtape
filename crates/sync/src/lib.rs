//! Downloads into the library: chunked file fetching, streaming into a sparse cache file,
//! source synchronisation, link parsing and the free-space guard. The job queue itself lives
//! in `mixtape_library::jobs`.

pub mod artists;
pub mod audio_source;
pub mod catalog;
pub mod discover;
pub mod disk;
pub mod downloader;
pub mod external;
pub mod fetch;
pub mod hls;
pub mod lastfm;
pub mod likes;
pub mod live;
pub mod lyrics;
pub mod mixtape_link;
pub mod peer;
pub mod qr;
#[cfg(test)]
mod qr_read;
pub mod radio_mix;
pub mod related;
pub mod search;
pub mod sources;
pub mod spotify;
pub mod stream;
pub mod ts;
pub mod url_import;

pub use reqwest;

#[cfg(test)]
mod test_http;
