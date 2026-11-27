//! ATILLA ARAMA - kutuphane kokesi.
//! Integration testleri (tests/) bu kutuphaneyi kullanir; binary (main.rs)
//! ayni modulleri bu kutuphaneden ithal eder.

pub mod classifier;
pub mod config;
pub mod control;
pub mod crawler;
pub mod db;
pub mod discovery;
pub mod events;
pub mod fetch;
pub mod frontier;
pub mod indexer;
pub mod logging;
pub mod models;
pub mod parser;
pub mod relevance;
pub mod robots;
pub mod serve;
pub mod ssrf;
pub mod textnorm;
pub mod urlnorm;
