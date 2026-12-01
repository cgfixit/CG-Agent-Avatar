//! Loopback chat client for a running CG-Agent-Harness, with account login
//! and self-password change. No agent execution or account administration.

pub mod client;
pub mod csrf;
pub mod discover;
pub mod display;
pub mod draft;
pub mod harness_setup;
pub mod home;
mod http;
pub mod launch;
pub mod memory;
pub mod mood;
pub mod ollama;
pub mod origin;
pub mod paths;
pub mod recall;
pub mod settings;
pub mod theme;
pub mod tls;
pub mod turn;
pub mod validate;
pub mod web_intent;

#[cfg(target_os = "macos")]
pub mod app;

pub use client::{ChatReply, Client, Status};
pub use mood::Mood;
pub use origin::LoopbackOrigin;
