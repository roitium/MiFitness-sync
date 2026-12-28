#![forbid(unsafe_code)]

pub mod auth;
pub mod canopus_connect;
pub mod canopus_package;
pub mod capture;
pub mod client;
pub mod cpc2;
pub mod crypto;
pub mod custom_ui;
pub mod device;
pub mod layer1;
pub mod layer2;
pub mod live;
pub mod health;
pub mod module_manager;
pub mod mpp1;
pub mod offline;
pub mod proto;
pub mod sar;
pub mod session;
pub mod sleep;
pub mod storage;
pub mod watchface;
pub mod waveform;

pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");
