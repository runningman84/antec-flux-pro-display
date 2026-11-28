# Antec Flux Pro (AF Pro) Display

This is a service that displays CPU and GPU temperatures on the [Antec Flux Pro](https://www.antec.com/product/case/flux-pro) display. It reads CPU and GPU temperatures using system sensors.

This is a fork of the original `antec-flux-pro-display` project by [Nish Tahir](https://github.com/niishtahir), to whom all credit for the original code belongs.

## Installation

### Quick Start (Recommended)

```
$ curl -fsSL https://raw.githubusercontent.com/nishtahir/antec-flux-pro-display/refs/heads/main/.ci/install.sh | bash 
```

### On Bazzite / Atomic (Immutable) Systems

The Debian package does not work on immutable (ostree-based) systems like Bazzite. Use the Bazzite installer instead:

```
$ curl -fsSL https://raw.githubusercontent.com/runningman84/antec-flux-pro-display/refs/heads/main/.ci/install-bazzite.sh | sudo bash
```

This installs the binary to `/usr/local/bin/af-pro-display` and sets up the udev rule and systemd unit under `/etc`.

### Using the Debian Package

Download the latest debian package from the [releases](https://github.com/nishtahir/antec-flux-pro-display/releases) page.

```bash
sudo apt install your-download-path/af-pro-display.deb
```

### Building from Source

1. Install Rust and Cargo:
```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

2. Clone and build the project:
```bash
git clone https://github.com/runningman84/antec-flux-pro-display.git
cd af-pro-display
cargo build --release
```

3. Build the debian package:
```bash
cargo install cargo-deb
cargo deb
```

The package will be created in `target/debian/`.

## Service Management

After installation, the service will automatically start. You can manage it using systemd:

```bash
# Check service status
sudo systemctl status af-pro-display

# View service logs
journalctl -u af-pro-display

# Stop the service
sudo systemctl stop af-pro-display

# Start the service
sudo systemctl start af-pro-display

# Disable service autostart
sudo systemctl disable af-pro-display

# Enable service autostart
sudo systemctl enable af-pro-display
```

## Troubleshooting

If you encounter permission errors:

1. Verify the device is connected:
```bash
lsusb | grep "2022:0522"
```

2. Check udev rules are loaded:
```bash
ls -l /dev/bus/usb/$(lsusb | grep "2022:0522" | cut -d' ' -f2,4 | sed 's/:/\//')
```

3. Check that the udev rule is active and the device node is world-accessible (mode `0666`):
```bash
ls -l /dev/bus/usb/$(lsusb | awk '/2022:0522/{print $2"/"$4}' | tr ':' '/')
```

4. Check service logs for errors:
```bash
journalctl -u af-pro-display -n 50 --no-pager
```

## Features

- Real-time CPU temperature monitoring
- GPU temperature support through sysfs hwmon (vendor agnostic)
- Multi-GPU support: reports the hottest GPU
- All GPU sensors are considered (edge, junction, memory — whichever the driver exposes)
- GPU model names resolved from the PCI ID database (e.g. `Navi 48 [Radeon RX 9070/9070 XT/9070 GRE]`); set `AF_PRO_PCI_IDS` to use a custom database
- Automatic USB device detection and management
- Systemd service integration

## Configuration

The service can be configured using the `config.toml` file. The default path is `~/.config/af-pro-display/config.toml` but this can be overridden by the `--config` flag.

The `config.toml` file has the following fields:

- `cpu_device`: The path to the CPU temperature file.
- `gpu_device`: The path to a GPU temperature file.
- `gpu_devices`: A list of GPU temperature files. The highest temperature of all devices is reported.
- `polling_interval`: The polling interval in milliseconds.

All auto-detected GPU devices are always considered, in addition to any configured via `gpu_device`/`gpu_devices`. When multiple GPUs are found, the one with the highest temperature is reported.

Example configuration:
```toml
cpu_device = "/sys/class/hwmon/hwmon0/temp1_input"
gpu_devices = [
    "/sys/class/drm/card0/hwmon/hwmon0/temp1_input",
    "/sys/class/drm/card1/hwmon/hwmon0/temp1_input",
]
polling_interval = 200
```

## Testing

To verify that the configuration, sensors and USB device all work before running the service for real, use the `--test` flag:

```bash
af-pro-display --test
```

It checks that the config file parses, reads every CPU/GPU temperature file (printing the values it found), and sends a test payload to the USB device. It exits with status `0` if everything is readable and `1` otherwise. A missing GPU is reported as a warning, not a failure, since the service works fine without one.

## Debugging

If the display shows nothing (or only one of the temperatures), run the service with `--debug` to see what it is reading and sending:

```console
$ af-pro-display --debug
debug: config file: /home/user/.config/af-pro-display/config.toml
debug: polling interval: 1000 ms
debug: CPU device: /sys/class/hwmon/hwmon7/temp1_input
debug: GPU devices:
  /sys/class/hwmon/hwmon1/temp1_input (Navi 48 [Radeon RX 9070/9070 XT/9070 GRE], edge)
  /sys/class/hwmon/hwmon1/temp2_input (Navi 48 [Radeon RX 9070/9070 XT/9070 GRE], junction)
  ...
debug: cpu=Some(66.875) gpu=Some(80.0)
  /sys/class/hwmon/hwmon1/temp1_input (Navi 48 [Radeon RX 9070/9070 XT/9070 GRE], edge): 58.0°C
  /sys/class/hwmon/hwmon1/temp3_input (Navi 48 [Radeon RX 9070/9070 XT/9070 GRE], mem): 72.0°C
  ...
  /sys/class/hwmon/hwmon2/temp3_input (Navi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M], mem): 80.0°C  <- reported to display
  ...
debug: endpoint 0x03, sending 64 bytes: 55 aa 01 01 06 06 06 08 08 00 00 23 00 00 ... 00
```

Everything is printed to stderr: the detected sensors once at startup, then on
every poll the read temperatures — each labeled with its meaning (`edge` = GPU
die temperature, `junction` = hottest hot-spot on the die, `mem` = VRAM
temperature) — with a `reported to display` marker on the sensor whose value
(the maximum across all GPUs and sensors) is encoded into the packet, plus the
exact bytes written to the USB device. The 12-byte temperature packet is zero-padded
to the display's full 64-byte HID report, matching the official iUnity service.
If the GPU device list is empty (or the GPU field in the payload is `ee ee ee`),
no GPU temperature is available to send — check the sensor paths with `--test`.
Note that the reported GPU temperature is only as dynamic as the underlying
sensors: at idle all sensors can sit at the same value for a while, which is
expected.

## Releasing

Releases are automated with [semantic-release](https://github.com/semantic-release/semantic-release). Pushing to `main` triggers the `Release` workflow, which runs the test suite and then determines the next version number from [Conventional Commits](https://www.conventionalcommits.org/) since the last release:

| Commit type | Example | Bump |
| --- | --- | --- |
| `feat:` | `feat: add multi-GPU support` | minor (`0.1.2` → `0.2.0`) |
| `fix:` | `fix: handle unreadable temp file` | patch (`0.1.2` → `0.1.3`) |
| `feat!:` / `BREAKING CHANGE:` | `feat!: rewrite USB protocol` | major (`0.1.2` → `1.0.0`) |

Other commit types (`docs:`, `chore:`, `ci:`, ...) never trigger a release on their own. When a release is created, the workflow:

1. Bumps `version` in `Cargo.toml` and updates `CHANGELOG.md` in a `chore(release): vX.Y.Z` commit
2. Tags the commit `vX.Y.Z` and publishes a GitHub Release with the generated notes
3. The tag push then triggers the `Rust` workflow, which builds the binary and .deb package (now carrying the new version) and uploads them to the release

Pull requests are checked against the Conventional Commits format by the `Validate Commits` workflow. You can also trigger a release on demand via the `workflow_dispatch` button on the `Release` workflow.

### Dependency updates

Dependency updates (Cargo.toml, npm devDependencies, GitHub Actions) are handled by the [Renovate](https://docs.renovatebot.com/) bot (see `renovate.json`), which opens pull requests with conventional commits: `fix(deps):` for production (Cargo) dependencies and `chore(deps):` for everything else. Merging a Cargo dependency update therefore cuts a patch release, while tooling-only updates (devDependencies, Actions) never create a release on their own. Patch updates are auto-merged, and everything else is grouped for review.

## Resources
* [cargo-deb](https://crates.io/crates/cargo-deb)
* Inspired by previous work written by [AKoskovich](https://github.com/AKoskovich/antec_flux_pro_display_service)

## License

This project is licensed under [GNU GENERAL PUBLIC LICENSE Version 3](LICENSE) - see the LICENSE file for details.

## Contributing

Contributions are welcome! Please feel free to submit a Pull Request.