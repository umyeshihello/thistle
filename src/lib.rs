//! A small web browser engine.
//!
//! A page goes through these modules in order: [`net`] fetches bytes, [`html`]
//! turns them into a [`dom`] tree, [`style`] and [`layout`] turn that into
//! positioned boxes, and [`canvas`] draws them. [`browser`] ties them together
//! into a user interface that does not depend on any windowing system.

pub mod browser;
pub mod canvas;
pub mod dom;
pub mod editor;
pub mod field;
pub mod font;
pub mod form;
pub mod html;
pub mod layout;
pub mod net;
pub mod page;
pub mod selection;
pub mod style;
pub mod url;
