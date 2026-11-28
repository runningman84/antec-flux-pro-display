mod config;
mod cpu;
mod gpu;
mod usb;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{fs, path::PathBuf, time::Duration};

use anyhow::Result;
use clap::Parser;

use config::{Config, FromConfigFile};
use cpu::default_cpu_device;
use gpu::{default_gpu_devices, max_temp};
use usb::UsbDevice;

#[derive(clap::Parser)]
#[clap(author, version, about, long_about = None)]
struct Cli {
    #[arg(short, long, default_value = "~/.config/af-pro-display/config.toml")]
    config: String,

    /// Verify that all sensors and the USB device are readable, then exit
    #[arg(short, long)]
    test: bool,

    /// Print detailed debug info: detected sensors and the exact payload
    /// sent to the display on every poll
    #[arg(short, long)]
    debug: bool,

    /// Send a fixed test temperature (CPU 41.1°C, GPU 52.2°C) in a specific
    /// wire format variant, to find out which format the display firmware
    /// expects: "12" (bare 12-byte packet), "64" (packet padded to a full
    /// 64-byte report), "13z" (13-byte packet with a leading zero, as the
    /// iUnity 2.x service sends), "64z" (64-byte report with a leading zero,
    /// as Windows HID writes send), "65z" (65 bytes on the wire: leading
    /// zero plus a full 64-byte report)
    #[arg(long, conflicts_with_all = ["test", "send"])]
    probe: Option<ProbeVariant>,

    /// Send fixed CPU and GPU temperatures (°C) instead of reading sensors,
    /// e.g. `--send 12.3 45.6`, to verify what the display shows
    #[arg(long, num_args = 2, value_names = ["CPU_TEMP", "GPU_TEMP"], conflicts_with = "test")]
    send: Option<Vec<f32>>,

    /// Send alternating temperatures (CPU 41.1/51.2, GPU 42.2/53.3) to check
    /// whether the display only refreshes a field when its value changes
    #[arg(long, conflicts_with_all = ["test", "send", "probe"])]
    blink: bool,
}

/// The wire format variants accepted by `--probe`.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeVariant {
    /// Bare 12-byte packet
    #[value(name = "12")]
    Bare12,
    /// Packet zero-padded to a full 64-byte report
    #[value(name = "64")]
    Padded64,
    /// 13-byte packet with a leading zero, as the iUnity 2.x service sends
    #[value(name = "13z")]
    Zero13,
    /// 64-byte report with a leading zero, as Windows HID writes send
    #[value(name = "64z")]
    Zero64,
    /// 65 bytes on the wire: leading zero plus a full 64-byte report
    #[value(name = "65z")]
    Zero65,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let config_path = shellexpand::tilde(&cli.config).to_string();
    let config_path = PathBuf::from(&config_path);
    if fs::File::open(&config_path).is_err() {
        eprintln!("Config file not found at: {}", config_path.display());
        eprintln!("Creating default config file...");

        let config_dir = config_path.parent().ok_or(anyhow::anyhow!(
            "Failed to get parent directory of config file"
        ))?;
        fs::create_dir_all(config_dir)?;
        fs::write(&config_path, toml::to_string(&Config::default())?)?;
    }

    let config = Config::from_config_file(&config_path)?;
    if cli.debug {
        eprintln!("debug: config file: {}", config_path.display());
        eprintln!("debug: polling interval: {} ms", config.polling_interval);
    }
    let cpu = config.cpu_device.or_else(default_cpu_device);

    // Combine all auto-detected GPU devices with the ones from the config file
    // (gpu_device and/or gpu_devices), then remove duplicates.
    let mut gpu_devices = default_gpu_devices();
    if let Some(device) = &config.gpu_device {
        gpu_devices.push(device.clone());
    }
    if let Some(devices) = &config.gpu_devices {
        gpu_devices.extend(devices.iter().cloned());
    }
    gpu_devices.sort();
    gpu_devices.dedup();

    if cli.debug {
        eprintln!("debug: CPU device: {}", cpu.as_deref().unwrap_or("<none>"));
        if gpu_devices.is_empty() {
            eprintln!("debug: GPU devices: <none detected>");
        } else {
            eprintln!("debug: GPU devices:");
            for device in &gpu_devices {
                eprintln!("  {}{}", device, gpu::describe(device));
            }
        }
    }

    if cli.test {
        let exit_code = run_test(&config_path, &cpu, &gpu_devices, cli.debug).unwrap_or(1);
        std::process::exit(exit_code);
    }

    let probe = cli.probe.as_ref().map(|variant| {
        let packet = probe_packet(*variant);
        eprintln!(
            "probe: variant {:?} ({} bytes), sending CPU 41.1 / GPU 52.2",
            variant, packet.len()
        );
        packet
    });
    let send = match &cli.send {
        Some(values) if values.len() == 2 => Some((values[0], values[1])),
        Some(_) => anyhow::bail!("--send expects exactly two values: --send CPU_TEMP GPU_TEMP"),
        None => None,
    };
    if let Some((cpu_value, gpu_value)) = &send {
        eprintln!(
            "send: sending fixed CPU {cpu_value} / GPU {gpu_value} every {} ms",
            config.polling_interval
        );
    }

    let device = UsbDevice::open(usb::VENDOR_ID, usb::PRODUCT_ID, cli.debug)?;

    // Handle CTRL+C and other termination gracefully
    let running = Arc::new(AtomicBool::new(true));
    let run = running.clone();
    ctrlc::set_handler(move || {
        run.store(false, Ordering::SeqCst);
    })
    .expect("Error setting Ctrl-C handler");

    // Loop until the program is terminated
    let mut tick = 0u64;
    while running.load(Ordering::SeqCst) {
        if let Some(packet) = &probe {
            device.send_raw(packet);
        } else if let Some((cpu_value, gpu_value)) = &send {
            device.send_payload(&Some(*cpu_value), &Some(*gpu_value));
        } else if cli.blink {
            // Alternate between two values every poll so a field that only
            // refreshes on change visibly flips on the display.
            let cpu = if tick.is_multiple_of(2) { 41.1f32 } else { 51.2 };
            let gpu = if tick.is_multiple_of(2) { 42.2f32 } else { 53.3 };
            if cli.debug {
                eprintln!("debug: blink cpu={cpu} gpu={gpu}");
            }
            device.send_payload(&Some(cpu), &Some(gpu));
        } else {
            let cpu_temp = &cpu.as_ref().and_then(|path| cpu::read_temp(path));

            // In debug mode each sensor is read once and that exact reading
            // is reported (so the logged values match what is sent), with a
            // marker on the sensor(s) whose value is reported to the display.
            let gpu_temp = if cli.debug {
                let readings: Vec<(String, f32)> = gpu_devices
                    .iter()
                    .filter_map(|device| {
                        gpu::read_temp(device).map(|temp| (device.clone(), temp))
                    })
                    .collect();
                let max = readings.iter().map(|(_, temp)| *temp).max_by(f32::total_cmp);
                eprintln!("debug: cpu={cpu_temp:?} gpu={max:?}");
                for (device, temp) in &readings {
                    let marker = if max.is_some_and(|m| m == *temp) {
                        "  <- reported to display"
                    } else {
                        ""
                    };
                    eprintln!("  {}{}: {temp:.1}°C{}", device, gpu::describe(device), marker);
                }
                max
            } else {
                max_temp(&gpu_devices)
            };

            device.send_payload(cpu_temp, &gpu_temp);
        }
        tick += 1;
        std::thread::sleep(Duration::from_millis(config.polling_interval));
    }

    // Finally, set the temps to zero before exiting (skipped in probe/send/
    // blink mode so the last test value stays on the display)
    if probe.is_none() && send.is_none() && !cli.blink {
        device.send_payload(&Some(0.0), &Some(0.0));
    }

    Ok(())
}

/// Builds the fixed probe packet (CPU 41.1°C, GPU 52.2°C) in the requested
/// wire format variant.
fn probe_packet(variant: ProbeVariant) -> Vec<u8> {
    let mut core = vec![85, 170, 1, 1, 6, 4, 1, 1, 5, 2, 2];
    let checksum = core.iter().fold(0u8, |acc, e| acc.wrapping_add(*e));
    core.push(checksum);
    match variant {
        ProbeVariant::Bare12 => core,
        ProbeVariant::Padded64 => {
            let mut p = core;
            p.resize(64, 0);
            p
        }
        ProbeVariant::Zero13 => {
            let mut p = vec![0];
            p.extend(core);
            p
        }
        ProbeVariant::Zero64 => {
            let mut p = vec![0];
            p.extend(core);
            p.resize(64, 0);
            p
        }
        ProbeVariant::Zero65 => {
            let mut p = vec![0];
            p.extend(core);
            p.resize(65, 0);
            p
        }
    }
}

#[cfg(test)]
mod test {
    use super::{probe_packet, ProbeVariant};

    #[test]
    fn test_probe_packet_variants() {
        let core: Vec<u8> = vec![85, 170, 1, 1, 6, 4, 1, 1, 5, 2, 2, 22];
        assert_eq!(probe_packet(ProbeVariant::Bare12), core);
        assert_eq!(probe_packet(ProbeVariant::Zero13), {
            let mut p = vec![0];
            p.extend(&core);
            p
        });
        let p64 = probe_packet(ProbeVariant::Padded64);
        assert_eq!(p64.len(), 64);
        assert_eq!(&p64[..12], &core[..]);
        assert!(p64[12..].iter().all(|&b| b == 0));
        let p64z = probe_packet(ProbeVariant::Zero64);
        assert_eq!(p64z.len(), 64);
        assert_eq!(p64z[0], 0);
        assert_eq!(&p64z[1..13], &core[..]);
        let p65z = probe_packet(ProbeVariant::Zero65);
        assert_eq!(p65z.len(), 65);
        assert_eq!(&p65z[1..13], &core[..]);
    }
}

/// Verify that the configuration, all sensors and the USB device are readable,
/// then return a 0/1 exit status.
fn run_test(config_path: &Path, cpu: &Option<String>, gpu_devices: &[String], debug: bool) -> Result<i32> {
    let mut failures = 0;

    println!("OK   Config  {} parsed successfully", config_path.display());

    let cpu_temp = cpu.as_ref().and_then(|path| cpu::read_temp(path));
    match (&cpu, cpu_temp) {
        (Some(path), Some(temp)) => println!("OK   CPU     {path} -> {temp:.1}°C"),
        (Some(path), None) => {
            eprintln!("FAIL CPU     {path} (unreadable)");
            failures += 1;
        }
        (None, _) => {
            eprintln!("FAIL CPU     no device configured or detected");
            failures += 1;
        }
    }

    let mut gpu_temp: Option<f32> = None;
    if gpu_devices.is_empty() {
        println!("WARN GPU     no device found; GPU temperature will be reported as unavailable");
    } else {
        for device in gpu_devices {
            match gpu::read_temp(device) {
                Some(temp) => {
                    // Annotate each sensor with its GPU name (from the PCI ID
                    // database) and sensor label (edge/junction/mem), when known.
                    println!("OK   GPU     {}{} -> {temp:.1}°C", device, gpu::describe(device));
                    gpu_temp = Some(gpu_temp.map_or(temp, |max| max.max(temp)));
                }
                None => {
                    eprintln!("FAIL GPU     {device} (unreadable)");
                    failures += 1;
                }
            }
        }
    }

    // rusb panics instead of returning an error when the USB subsystem is not
    // available at all (e.g. containers), so catch that as a test failure.
    let usb_check = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let device = UsbDevice::open(usb::VENDOR_ID, usb::PRODUCT_ID, debug)?;
        device.send_payload(&cpu_temp, &gpu_temp);
        Ok::<(), anyhow::Error>(())
    }));
    match usb_check {
        Ok(Ok(())) => {
            let vid = usb::VENDOR_ID;
            let pid = usb::PRODUCT_ID;
            println!("OK   USB     {vid:04x}:{pid:04x} -> test payload sent");
        }
        Ok(Err(e)) => {
            eprintln!("FAIL USB     {e}");
            failures += 1;
        }
        Err(_) => {
            eprintln!("FAIL USB     USB subsystem not available");
            failures += 1;
        }
    }

    if failures == 0 {
        println!("All checks passed");
        Ok(0)
    } else {
        eprintln!("{failures} check(s) failed");
        Ok(1)
    }
}
