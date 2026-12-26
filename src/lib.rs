//! Lean Engine: a lightweight browser engine written in Rust.
//!
//! Pipeline (M1): URL / HTML source -> DOM -> computed style -> layout -> paint -> PNG.
//!
//! The crate is split so that later milestones (JavaScript, networking features,
//! extensions, an embedding API for a browser shell) can be added without reshaping
//! the core:
//!
//! * [`net`]    – HTTP(S) and file loading
//! * [`dom`]    – HTML parsing (html5ever) and tree helpers
//! * [`style`]  – user-agent styles and inherited properties
//! * [`text`]   – font loading, measuring and glyph rasterisation
//! * [`layout`] – block / inline layout, line breaking, images
//! * [`paint`]  – software RGBA canvas, alpha blending, PNG encoding
//! * [`engine`] – high level "render this URL / this HTML into a PNG" entry points

pub mod cache;
pub mod colors;
pub mod cookies;
pub mod css;
pub mod dom;
pub mod engine;
pub mod js;
pub mod layout;
pub mod net;
pub mod paint;
pub mod psl;
pub mod selector;
pub mod session;
pub mod style;
pub mod text;
pub mod viewer;

pub use engine::{render_file, render_source, render_url, RenderOptions, Rendered};
pub use js::*;
pub use layout::LinkRect;
pub use session::{
    Engine, EngineConfig, EngineEvent, HistoryEntry, LoadingState, Session, View, ViewId,
    ViewOptions,
};
