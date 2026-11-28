use anyhow::Result;
use serde::de::DeserializeOwned;
use serde_derive::{Deserialize, Serialize};
use std::{default::Default, fs, path::Path};

#[derive(Serialize, Deserialize, Debug)]
pub struct Config {
    pub cpu_device: Option<String>,
    /// Single GPU temperature file. Use `gpu_devices` for multi-GPU setups.
    pub gpu_device: Option<String>,
    /// GPU temperature files. The highest temperature of all devices is reported.
    pub gpu_devices: Option<Vec<String>>,
    pub polling_interval: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            cpu_device: None,
            gpu_device: None,
            gpu_devices: None,
            polling_interval: 1000,
        }
    }
}

pub trait FromConfigFile {
    /// Load ourselves from the configuration file located at @path
    fn from_config_file<P: AsRef<Path>>(path: P) -> Result<Self>
    where
        Self: Sized;
}

impl<T: DeserializeOwned> FromConfigFile for T {
    fn from_config_file<P: AsRef<Path>>(path: P) -> Result<Self> {
        let config = fs::read_to_string(path)?;
        Ok(toml::from_str(&config)?)
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn test_config_default() {
        let config = Config::default();
        assert!(config.cpu_device.is_none());
        assert!(config.gpu_device.is_none());
        assert!(config.gpu_devices.is_none());
        assert_eq!(config.polling_interval, 1000);
    }

    #[test]
    fn test_config_with_gpu_devices() {
        let config: Config = toml::from_str(
            r#"
cpu_device = "/sys/class/hwmon/hwmon0/temp1_input"
gpu_devices = [
    "/sys/class/drm/card0/hwmon/hwmon0/temp1_input",
    "/sys/class/drm/card1/hwmon/hwmon0/temp1_input",
]
polling_interval = 200
"#,
        )
        .unwrap();
        assert_eq!(
            config.cpu_device.as_deref(),
            Some("/sys/class/hwmon/hwmon0/temp1_input")
        );
        assert!(config.gpu_device.is_none());
        assert_eq!(
            config.gpu_devices.as_deref(),
            Some(
                &vec![
                    "/sys/class/drm/card0/hwmon/hwmon0/temp1_input".to_string(),
                    "/sys/class/drm/card1/hwmon/hwmon0/temp1_input".to_string(),
                ][..]
            ),
        );
        assert_eq!(config.polling_interval, 200);
    }

    #[test]
    fn test_config_with_single_gpu_device() {
        let config: Config = toml::from_str(
            r#"
gpu_device = "/sys/class/drm/card0/hwmon/hwmon0/temp1_input"
polling_interval = 1000
"#,
        )
        .unwrap();
        assert_eq!(
            config.gpu_device.as_deref(),
            Some("/sys/class/drm/card0/hwmon/hwmon0/temp1_input"),
        );
        assert!(config.gpu_devices.is_none());
    }

    #[test]
    fn test_config_missing_optional_fields() {
        // Old config files without the gpu fields must still parse.
        let config: Config = toml::from_str(r#"polling_interval = 1000"#).unwrap();
        assert!(config.cpu_device.is_none());
        assert!(config.gpu_device.is_none());
        assert!(config.gpu_devices.is_none());
    }
}
