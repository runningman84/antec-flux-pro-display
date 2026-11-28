use std::{fs, path::Path, str::FromStr, sync::OnceLock};

pub fn read_temp(device: &str) -> Option<f32> {
    fs::read_to_string(device)
        .inspect_err(|e| eprintln!("Error getting GPU temp: {e}"))
        .map(|content| content.trim().to_string())
        .map(|s| f32::from_str(&s).unwrap())
        .map(|num| num / 1000.0)
        .ok()
}

/// Collects all GPU temperature sensor files reported by the system.
/// This includes every exposed sensor (edge, junction, memory, ...) for each
/// GPU, so the reported value reflects the hottest part of the GPU.
pub fn default_gpu_devices() -> Vec<String> {
    let mut devices = Vec::new();

    // Scan all hwmon devices and keep the ones whose parent PCI device is a
    // display controller (PCI major class 0x03). GPU drivers (amdgpu, nvidia,
    // i915, ...) all register their temperature sensors this way, so this is
    // vendor agnostic.
    if let Ok(hwmons) = fs::read_dir("/sys/class/hwmon") {
        for hwmon in hwmons.flatten() {
            if is_display_controller(&hwmon.path()) {
                devices.extend(temp_sensor_paths(&hwmon.path()));
            }
        }
    }

    // Additionally scan the hwmons linked from DRM cards, in case a driver
    // only exposes its temperature there.
    if let Ok(drm) = fs::read_dir("/sys/class/drm") {
        for card in drm.flatten() {
            let name = card.file_name();
            if !name.to_string_lossy().starts_with("card") {
                continue;
            }
            let hwmons = match fs::read_dir(card.path().join("hwmon")) {
                Ok(hwmons) => hwmons,
                Err(_) => continue,
            };
            for hwmon in hwmons.flatten() {
                devices.extend(temp_sensor_paths(&hwmon.path()));
            }
        }
    }

    devices.sort();
    devices.dedup();

    if devices.is_empty() {
        eprintln!("Could not find GPU temp paths");
    }
    devices
}

/// Candidate locations of the PCI ID database (the `pci.ids` file used by
/// `lspci`), as found on common Linux distributions.
const PCI_IDS_PATHS: &[&str] = &[
    "/usr/share/hwdata/pci.ids",
    "/usr/share/pci.ids",
    "/usr/share/misc/pci.ids",
];

static PCI_IDS_DB: OnceLock<Option<String>> = OnceLock::new();

/// Returns a human-readable name for the GPU a sensor belongs to (e.g.
/// `Navi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M]`), looked up in the
/// PCI ID database. Falls back to the raw PCI ID (e.g. `PCI 1002:7550`) if
/// the database is unavailable or has no entry for the device.
pub fn device_name(sensor: &str) -> Option<String> {
    let hwmon_dir = Path::new(sensor).parent()?;
    let device = fs::canonicalize(hwmon_dir.join("device")).ok()?;
    let read_id = |file: &str| -> Option<String> {
        fs::read_to_string(device.join(file))
            .ok()
            .map(|s| s.trim().trim_start_matches("0x").to_string())
            .filter(|s| !s.is_empty())
    };
    let (vendor, device_id) = (read_id("vendor")?, read_id("device")?);
    lookup_pci_name(&vendor, &device_id).or_else(|| Some(format!("PCI {vendor}:{device_id}")))
}

/// Looks up a PCI `vendor:device` ID in the PCI ID database.
pub fn lookup_pci_name(vendor: &str, device: &str) -> Option<String> {
    let db = PCI_IDS_DB.get_or_init(|| {
        // The AF_PRO_PCI_IDS env var can point at a custom (e.g. more up-to-date)
        // database.
        std::env::var("AF_PRO_PCI_IDS")
            .ok()
            .and_then(|p| fs::read_to_string(p).ok())
            .or_else(|| {
                PCI_IDS_PATHS
                    .iter()
                    .find(|p| fs::metadata(p).is_ok())
                    .and_then(|p| fs::read_to_string(p).ok())
            })
    });
    let db = db.as_ref()?;
    pci_name_from_db(db, vendor, device)
}

/// Finds the device name for `vendor`/`device` in the raw `pci.ids` content.
/// Handles both the current format (bare vendor lines, tab-indented device
/// lines, double-tab-indented subsystem lines) and the legacy format
/// (`V`-prefixed vendor lines, `SS`-prefixed subsystem lines).
fn pci_name_from_db(db: &str, vendor: &str, device: &str) -> Option<String> {
    let mut in_vendor = false;
    for line in db.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let indented = line.starts_with(|c: char| c.is_whitespace());
        let mut parts = line.split_whitespace();
        let first = parts.next().unwrap_or("");
        if !indented {
            // Top-level vendor line: "V1002  AMD..." (legacy) or
            // "1002  AMD..." (current). Class entries (e.g. "C03") simply
            // never match a 4-digit hex vendor ID.
            in_vendor = first
                .strip_prefix('V')
                .unwrap_or(first)
                .eq_ignore_ascii_case(vendor);
            continue;
        }
        if !in_vendor {
            continue;
        }
        // Indented lines: device entries, plus subsystem entries which must
        // be skipped ("SS1002 0e3b  Name" in the legacy format, double-tab
        // indented in the current format).
        if first.starts_with("SS") || line.starts_with("\t\t") {
            continue;
        }
        if first.eq_ignore_ascii_case(device) {
            let name = parts.collect::<Vec<_>>().join(" ");
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

/// Returns the label of a sensor (e.g. `edge`, `junction`, `mem`) if the
/// hwmon driver provides one.
pub fn sensor_label(sensor: &str) -> Option<String> {
    let path = Path::new(sensor);
    let file_name = path.file_name()?.to_string_lossy();
    let label_name = file_name.strip_suffix("_input")?.to_string() + "_label";
    let label = fs::read_to_string(path.parent()?.join(label_name)).ok()?;
    let label = label.trim().to_string();
    (!label.is_empty()).then_some(label)
}

/// Returns a human-readable annotation for a sensor, e.g.
/// `(Navi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M], edge)`, or an empty
/// string if neither the GPU name nor a sensor label is known.
pub fn describe(sensor: &str) -> String {
    let mut info: Vec<String> = Vec::new();
    if let Some(name) = device_name(sensor) {
        info.push(name);
    }
    if let Some(label) = sensor_label(sensor) {
        info.push(label);
    }
    if info.is_empty() {
        String::new()
    } else {
        format!(" ({})", info.join(", "))
    }
}

/// Returns all readable `tempN_input` files in a hwmon directory.
fn temp_sensor_paths(hwmon_path: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(hwmon_path) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            if name.starts_with("temp") && name.ends_with("_input") {
                Some(entry.path().to_string_lossy().to_string())
            } else {
                None
            }
        })
        .filter(|path| fs::read_to_string(path).is_ok())
        .collect()
}

/// Returns true if the hwmon's parent device is a PCI display controller
/// (major class 0x03), which is how GPU drivers export their temperature.
fn is_display_controller(hwmon_path: &Path) -> bool {
    let device = match fs::canonicalize(hwmon_path.join("device")) {
        Ok(device) => device,
        Err(_) => return false,
    };
    match fs::read_to_string(device.join("class")) {
        Ok(class) => class.trim().trim_start_matches("0x").starts_with("03"),
        Err(_) => false,
    }
}

/// Returns the highest temperature found among the given devices.
pub fn max_temp(devices: &[String]) -> Option<f32> {
    let mut max: Option<f32> = None;
    for device in devices {
        if let Some(temp) = read_temp(device) {
            max = Some(max.map_or(temp, |current| current.max(temp)));
        }
    }
    max
}

#[cfg(test)]
mod test {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Writes millidegree content to a unique temp file and returns its path.
    fn temp_file(content: &str) -> std::path::PathBuf {
        let n = FILE_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "af-pro-display-gpu-test-{}-{}",
            std::process::id(),
            n
        ));
        fs::write(&path, content).unwrap();
        path
    }

    fn path_string(path: &std::path::Path) -> String {
        path.to_str().unwrap().to_string()
    }

    #[test]
    fn test_read_temp() {
        let path = temp_file("55000\n");
        let temp = read_temp(&path_string(&path));
        fs::remove_file(&path).ok();
        assert_eq!(temp, Some(55.0));
    }

    #[test]
    fn test_read_temp_missing_file() {
        assert_eq!(read_temp("/nonexistent/temp1_input"), None);
    }

    #[test]
    fn test_max_temp_picks_highest() {
        let low = temp_file("40000\n");
        let high = temp_file("75000\n");
        let mid = temp_file("60000\n");
        let devices = vec![path_string(&low), path_string(&high), path_string(&mid)];
        assert_eq!(max_temp(&devices), Some(75.0));
        for path in [low, high, mid] {
            fs::remove_file(path).ok();
        }
    }

    #[test]
    fn test_max_temp_skips_unreadable_devices() {
        let good = temp_file("50000\n");
        let devices = vec!["/nonexistent/temp1_input".to_string(), path_string(&good)];
        assert_eq!(max_temp(&devices), Some(50.0));
        fs::remove_file(good).ok();
    }

    #[test]
    fn test_max_temp_no_devices() {
        assert_eq!(max_temp(&[]), None);
    }

    #[test]
    fn test_is_display_controller() {
        let dir = std::env::temp_dir().join(format!(
            "af-pro-display-gpu-ctrl-test-{}",
            std::process::id()
        ));
        let hwmon = dir.join("hwmon1");
        let dev = dir.join("0000:03:00.0");
        fs::create_dir_all(&dev).unwrap();
        fs::create_dir_all(&hwmon).unwrap();
        fs::write(dev.join("class"), "0x030200\n").unwrap();
        std::os::unix::fs::symlink("../0000:03:00.0", hwmon.join("device")).unwrap();
        assert!(is_display_controller(&hwmon));

        // A network controller must not match.
        fs::write(dev.join("class"), "0x020000\n").unwrap();
        assert!(!is_display_controller(&hwmon));

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_is_display_controller_no_device() {
        let dir = std::env::temp_dir().join(format!(
            "af-pro-display-gpu-nodev-test-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        assert!(!is_display_controller(&dir));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_temp_sensor_paths() {
        let dir = std::env::temp_dir().join(format!(
            "af-pro-display-gpu-sensors-test-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("temp1_input"), "55000\n").unwrap();
        fs::write(dir.join("temp2_input"), "66000\n").unwrap();
        fs::write(dir.join("temp3_input"), "72000\n").unwrap();
        // Non-sensor files must be ignored.
        fs::write(dir.join("temp1_label"), "edge\n").unwrap();
        fs::write(dir.join("name"), "amdgpu\n").unwrap();

        let paths = temp_sensor_paths(&dir);
        assert_eq!(paths.len(), 3);
        assert!(paths.iter().all(|p| p.ends_with("_input")));

        fs::remove_dir_all(&dir).ok();
    }

    const SAMPLE_DB: &str = "\
# PCI ID database (excerpt)
C\tVideo controller
V1002\tAdvanced Micro Devices, Inc. [AMD/ATI]
\t7550\tNavi 48 [Radeon RX 9070/9070 XT/9070 GRE]
\t744c\tNavi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M]
V10de\tNVIDIA Corporation
\t014f\tGeForce 6200
";

    /// Current pci.ids format (>= 2026): bare vendor lines, single-tab
    /// device lines, double-tab subsystem lines.
    const SAMPLE_DB_CURRENT: &str = "\
# Syntax:
# vendor  vendor_name
# \tdevice  device_name
# \t\tsubvendor subdevice  subsystem_name
1002\tAdvanced Micro Devices, Inc. [AMD/ATI]
\t164e\tRaphael [Radeon 610M]
\t744c\tNavi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M]
\t7550\tNavi 48 [Radeon RX 9070/9070 XT/9070 GRE]
\t\t1002 7550\tNavi 48 XTX [Radeon RX 9070 XT Gaming OC ICE 16G]
10de\tNVIDIA Corporation
\t014f\tGeForce 6200
";

    #[test]
    fn test_pci_name_from_db() {
        assert_eq!(
            pci_name_from_db(SAMPLE_DB, "1002", "7550"),
            Some("Navi 48 [Radeon RX 9070/9070 XT/9070 GRE]".to_string())
        );
        assert_eq!(
            pci_name_from_db(SAMPLE_DB, "1002", "744c"),
            Some("Navi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M]".to_string())
        );
        // IDs are case-insensitive (sysfs reports lowercase, the db is uppercase).
        assert_eq!(
            pci_name_from_db(SAMPLE_DB, "10de", "014F"),
            Some("GeForce 6200".to_string())
        );
        // Unknown device or vendor.
        assert_eq!(pci_name_from_db(SAMPLE_DB, "1002", "ffff"), None);
        assert_eq!(pci_name_from_db(SAMPLE_DB, "1234", "7550"), None);
        // A device ID must not match under a different vendor.
        assert_eq!(pci_name_from_db(SAMPLE_DB, "1234", "014f"), None);
        // The current (unprefixed) format must work too.
        assert_eq!(
            pci_name_from_db(SAMPLE_DB_CURRENT, "1002", "7550"),
            Some("Navi 48 [Radeon RX 9070/9070 XT/9070 GRE]".to_string())
        );
        assert_eq!(
            pci_name_from_db(SAMPLE_DB_CURRENT, "1002", "164e"),
            Some("Raphael [Radeon 610M]".to_string())
        );
        // Subsystem entries must not be mistaken for device entries.
        assert_eq!(pci_name_from_db(SAMPLE_DB_CURRENT, "1002", "1002"), None);
        assert_eq!(pci_name_from_db(SAMPLE_DB, "1002", "ss1002"), None);
    }

    #[test]
    fn test_device_name_fallback_to_pci_id() {
        // Fake hwmon whose device carries a vendor/device ID that is almost
        // certainly absent from any installed pci.ids database; the raw ID
        // fallback must be returned regardless of whether the db exists.
        let dir = std::env::temp_dir().join(format!(
            "af-pro-display-gpu-pci-test-{}",
            std::process::id()
        ));
        let hwmon = dir.join("hwmon9");
        let dev = dir.join("dev0");
        fs::create_dir_all(&dev).unwrap();
        fs::create_dir_all(&hwmon).unwrap();
        fs::write(dev.join("vendor"), "0x1234\n").unwrap();
        fs::write(dev.join("device"), "0xdead\n").unwrap();
        std::os::unix::fs::symlink("../dev0", hwmon.join("device")).unwrap();
        fs::write(hwmon.join("temp1_input"), "50000\n").unwrap();

        let sensor = hwmon.join("temp1_input").to_string_lossy().to_string();
        assert_eq!(device_name(&sensor), Some("PCI 1234:dead".to_string()));

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_device_name_no_device() {
        assert_eq!(device_name("/nonexistent/hwmon1/temp1_input"), None);
    }

    #[test]
    fn test_sensor_label() {
        let dir = std::env::temp_dir().join(format!(
            "af-pro-display-gpu-label-test-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("temp1_input"), "55000\n").unwrap();
        fs::write(dir.join("temp1_label"), "edge\n").unwrap();
        fs::write(dir.join("temp2_input"), "66000\n").unwrap();
        fs::write(dir.join("temp2_label"), "\n").unwrap();

        let with_label = dir.join("temp1_input").to_string_lossy().to_string();
        assert_eq!(sensor_label(&with_label), Some("edge".to_string()));

        // Empty or missing labels must yield None.
        let empty_label = dir.join("temp2_input").to_string_lossy().to_string();
        assert_eq!(sensor_label(&empty_label), None);
        let no_label = dir.join("temp3_input").to_string_lossy().to_string();
        assert_eq!(sensor_label(&no_label), None);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_temp_sensor_paths_empty() {
        let dir = std::env::temp_dir().join(format!(
            "af-pro-display-gpu-nosensors-test-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("name"), "amdgpu\n").unwrap();
        assert!(temp_sensor_paths(&dir).is_empty());
        fs::remove_dir_all(&dir).ok();
    }
}
