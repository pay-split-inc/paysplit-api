//! Settings, read once at startup from environment variables (or `.env` locally).

use figment::{Figment, providers::Env};
use secrecy::SecretString;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Config {
    /// `SecretString` keeps passwords out of logs.
    pub database_url: SecretString,
    pub redis_url: SecretString,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub log_format: LogFormat,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    #[default]
    Text,
    Json,
}

fn default_port() -> u16 {
    8090
}

impl Config {
    pub fn load() -> Result<Self, Box<figment::Error>> {
        Figment::new()
            .merge(Env::raw().only(&["DATABASE_URL", "REDIS_URL", "PORT", "LOG_FORMAT"]))
            .extract()
            .map_err(Box::new)
    }
}
