//! A browser engine written from scratch, measured against Chrome pixel by pixel.
//!
//! The pipeline is a straight line, and each stage is its own module:
//!
//! 1. [`html`] parses markup into a [`dom::Document`].
//! 2. [`css`] parses stylesheets and matches selectors.
//! 3. [`engine::cascade`] runs the cascade and computes a style for every node.
//! 4. [`engine::layout`] turns styled elements into positioned fragments.
//! 5. [`engine::paint`] draws those fragments into an [`image::Image`].
//!
//! [`page::Page`] wraps the whole pipeline behind one type. The [`chrome`],
//! [`diff`] and [`report`] modules exist to check the result against a real
//! browser and are not part of the engine itself.
//!
//! ```
//! use wavelength::{Page, Viewport};
//!
//! let page = Page::load(
//!     "<div id='box' style='width: 100px; height: 50px; background: teal'></div>",
//!     Viewport { width: 320, height: 240 },
//! );
//! let boxes = page.select("#box").unwrap();
//! let bounds = page.bounds(boxes[0]).unwrap();
//! assert_eq!((bounds.x, bounds.y, bounds.width, bounds.height), (8.0, 8.0, 100.0, 50.0));
//! assert_eq!(page.render().pixel(8, 8), Some([0, 128, 128, 255]));
//! ```

#[cfg(feature = "window")]
pub mod agent;
pub mod autohint;
pub mod brotli;
#[cfg(feature = "window")]
pub mod browse;
mod cff;
pub mod chrome;
pub mod cookies;
pub mod css;
pub mod diff;
pub mod dom;
pub mod edit;
pub mod engine;
pub mod error;
pub mod font;
pub mod gridfit;
pub mod html;
pub mod idb;
pub mod image;
mod inflate;
mod installed;
#[cfg(feature = "window")]
mod json;
pub mod net;
pub mod page;
pub mod policy;
pub mod profile;
pub mod report;
#[cfg(feature = "js")]
pub mod script;
pub mod session;
pub mod sfnt;
pub mod shape;
pub mod suffix;
pub mod units;
pub mod url;
pub mod values;
mod woff;
pub mod woff2;

pub use error::{Error, Result};
pub use page::{Page, Viewport};
#[cfg(feature = "window")]
mod atlas;
#[cfg(feature = "window")]
mod bookmarks;
#[cfg(all(feature = "window", feature = "js"))]
mod dialogs;
#[cfg(feature = "window")]
mod disk;
#[cfg(feature = "window")]
mod favicon;
#[cfg(feature = "window")]
mod find;
#[cfg(feature = "window")]
#[cfg_attr(
    not(feature = "js"),
    allow(
        dead_code,
        reason = "without scripts there is no console to read or page to ask"
    )
)]
mod inspect;
#[cfg(feature = "window")]
mod keep;
#[cfg(feature = "window")]
mod mcp;
#[cfg(feature = "window")]
mod pages;
#[cfg(feature = "window")]
mod pdf;
#[cfg(feature = "js")]
mod player;
#[cfg(feature = "window")]
mod preferences;
#[cfg(feature = "window")]
mod prompt;
#[cfg(feature = "window")]
mod reading;
#[cfg(feature = "window")]
mod settings;
#[cfg(feature = "window")]
mod sites;
#[cfg(feature = "window")]
mod suggest;
#[cfg(feature = "window")]
mod toolbar;
#[cfg(feature = "window")]
mod trie;
#[cfg(any(feature = "window", feature = "js"))]
mod view;
#[cfg(feature = "window")]
mod vim;
