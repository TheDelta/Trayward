//! The web companion's server: a small page on the local network, so a phone can see
//! what the flyout shows and a session's live view. Experimental and off by default
//! (the app starts it only when the user switches it on), and:
//!
//! - **HTTPS only**, with a certificate Trayward makes itself ([`cert`]); the port
//!   never speaks plain HTTP.
//! - **Paired devices only** ([`pairing`]): a one-time code in a QR code gives a phone
//!   a key of its own, which can be taken back on its own. No passwords.
//! - **Read-only**: nothing on the page changes anything on the PC. Pairing is the one
//!   `POST`.
//! - **Strict** ([`http`], [`checks`]): small requests, only `GET` and `POST`, its own
//!   host names, its own origin, fixed security headers, no CORS.
//! - **Bounded** ([`server`]): few connections and streams, time limits on all of them,
//!   a thread each, never the UI thread.
//!
//! The page itself and the data it shows come from the app ([`router::Site`]); the
//! events it pushes go through [`events`]. See docs/how-it-works.md, "The web
//! companion".

pub mod cert;
pub mod checks;
pub mod events;
pub mod http;
pub mod pairing;
pub mod router;
pub mod server;

// End to end, with a real certificate and TLS: Windows only, for now.
#[cfg(test)]
#[cfg(windows)]
mod tests;
