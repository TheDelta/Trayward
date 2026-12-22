//! The web companion's server: a small page on the local network, so a phone can see
//! what the flyout shows and a session's live view. Experimental and off by default
//! (the app starts it only when the user switches it on), and:
//!
//! - **HTTPS only**, with a server certificate signed by a CA Trayward makes itself
//!   ([`cert`]), which the phone installs; the port never speaks plain HTTP, and no other
//!   program can bind it while the server runs.
//! - **Paired devices only** ([`pairing`]): a one-time code in a QR code gives a phone
//!   a key of its own, which can be taken back on its own, and goes after 90 days unseen.
//!   No passwords.
//! - **Read-only**, but for one thing the user switches on: nothing on the page changes
//!   anything on the PC, except a text a phone sends a session to type, with a right per
//!   device, a PIN and strict limits ([`send`], experimental and off by default), typed only
//!   into an empty input line ([`screen`]).
//! - **Strict** ([`http`], [`checks`]): small requests, only `GET` and `POST`, its own
//!   host names, its own origin, fixed security headers, no CORS.
//! - **Bounded** ([`server`]): few connections and streams, time limits on all of them,
//!   a thread each, never the UI thread.
//!
//! The page itself and the data it shows come from the app ([`router::Site`]): the
//! app's files in a [`page::Page`], with the status and live views as JSON
//! ([`data`]); the events it pushes go through [`events`]. When and where it runs (the PC's addresses on
//! private networks only, started again when they change) is [`companion`]'s, on a
//! thread of its own. See docs/how-it-works.md, "The web companion".

pub mod activity;
pub mod cert;
pub mod checks;
pub mod companion;
pub mod data;
pub mod events;
pub mod http;
pub mod page;
pub mod pairing;
pub mod ranges;
pub mod router;
pub mod rows;
pub mod screen;
pub mod send;
pub mod server;
pub mod site;

pub use ranges::local_range;

// End to end, with a real certificate and TLS, through Windows' own TLS client (SChannel); on
// Linux the server's TLS and certificates have their own tests (os/linux/tls.rs, web/cert.rs).
#[cfg(test)]
#[cfg(windows)]
mod tests;
