use std::time::Duration;

use anyhow::Result;

pub const VENDOR_ID: u16 = 0x2022;
pub const PRODUCT_ID: u16 = 0x0522;

pub struct UsbDevice {
    handle: rusb::DeviceHandle<rusb::GlobalContext>,
    debug: bool,
}

impl UsbDevice {
    pub fn open(vendor_id: u16, product_id: u16, debug: bool) -> Result<Self> {
        match rusb::open_device_with_vid_pid(vendor_id, product_id) {
            Some(handle) => {
                // Detach the kernel driver if it is attached
                if handle.kernel_driver_active(0).unwrap_or(false) {
                    handle.detach_kernel_driver(0).unwrap_or(());
                }
                // Claim the interface so we can communicate with the device
                // This is necessary to access the device and avoid IO errors
                handle.claim_interface(0).unwrap_or_else(|e| {
                    eprintln!("Error claiming interface: {e:?}");
                    std::process::exit(1);
                });
                Ok(Self {
                    handle,
                    debug,
                })
            }
            None => {
                // Check if device is visible at all
                let devices = match rusb::devices() {
                    Ok(devices) => devices,
                    Err(e) => {
                        eprintln!("Error getting devices: {e}");
                        std::process::exit(1);
                    }
                };

                for device in devices.iter() {
                    let device_desc = match device.device_descriptor() {
                        Ok(desc) => desc,
                        Err(e) => {
                            eprintln!("Error getting device descriptor: {e}");
                            std::process::exit(1);
                        }
                    };

                    if device_desc.vendor_id() == VENDOR_ID
                        && device_desc.product_id() == PRODUCT_ID
                    {
                        eprintln!("Permission denied accessing USB device.");
                        eprintln!("Please ensure udev rules are properly configured.");
                        std::process::exit(1);
                    }
                }
                eprintln!("USB device not found. Is it connected?");
                eprintln!("Looking for device {VENDOR_ID:04x}:{PRODUCT_ID:04x}");
                std::process::exit(1);
            }
        }
    }

    pub fn send_payload(&self, cpu_temp: &Option<f32>, gpu_temp: &Option<f32>) {
        let mut payload = generate_payload(cpu_temp, gpu_temp);

        // The display expects the full-size HID report: the 12-byte packet
        // zero-padded to the endpoint's max packet size (64 bytes). The
        // official iUnity service and Linux's hidraw interface both send the
        // padded report; with a short packet the display only updates the
        // fields within the bytes that are actually written (CPU), and the
        // GPU field stays stale/blank.
        let report_size = self
            .endpoint()
            .map(|(_, max_packet)| max_packet as usize)
            .unwrap_or(64)
            .max(payload.len());
        payload.resize(report_size, 0);

        self.write_report(&payload);
    }

    /// Writes an arbitrary byte sequence to the display's OUT endpoint,
    /// without padding or other modification. Used by the probe mode.
    pub fn send_raw(&self, data: &[u8]) {
        self.write_report(data);
    }

    /// Finds the first interrupt OUT endpoint (if any) and returns its
    /// (address, max packet size).
    fn endpoint(&self) -> Option<(u8, u16)> {
        let config_desc = match self.handle.device().config_descriptor(0) {
            Ok(desc) => desc,
            Err(e) => {
                eprintln!("Error getting config descriptor: {e}");
                std::process::exit(1);
            }
        };
        config_desc
            .interfaces()
            .flat_map(|interface| interface.descriptors())
            .flat_map(|desc| desc.endpoint_descriptors())
            .find(|endpoint| {
                endpoint.transfer_type() == rusb::TransferType::Interrupt
                    && endpoint.direction() == rusb::Direction::Out
            })
            .map(|endpoint| (endpoint.address(), endpoint.max_packet_size()))
    }

    /// Writes `data` to the display's OUT endpoint, claiming the interface
    /// first (necessary to avoid IO errors).
    fn write_report(&self, data: &[u8]) {
        let endpoint_address = self
            .endpoint()
            .map(|(address, _)| address)
            // This appears to be the correct endpoint on my machine
            // Seems reasonable as the default
            .unwrap_or(0x03);

        // Detach the kernel driver if it is attached
        if self.handle.kernel_driver_active(0).unwrap_or(false) {
            self.handle.detach_kernel_driver(0).unwrap_or_else(|e| {
                eprintln!("Error detaching kernel driver: {e}");
                std::process::exit(1);
            });
        }
        self.handle.release_interface(0).unwrap_or_else(|e| {
            eprintln!("Error releasing interface: {e}");
            std::process::exit(1);
        });
        // Claim the interface so we can communicate with the device
        // This is necessary to access the device and avoid IO errors
        self.handle.claim_interface(0).unwrap_or_else(|e| {
            eprintln!("Error claiming interface: {e:?}");
            std::process::exit(1);
        });

        if self.debug {
            eprintln!(
                "debug: endpoint {endpoint_address:#04x}, sending {} bytes: {}",
                data.len(),
                data.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
            );
        }

        match self
            .handle
            .write_bulk(endpoint_address, data, Duration::from_millis(1000))
        {
            Ok(_) => (),
            Err(e) => {
                eprintln!("Error writing bulk: {e:?}");
                std::process::exit(1);
            }
        }
    }
}

fn generate_payload(cpu_temp: &Option<f32>, gpu_temp: &Option<f32>) -> Vec<u8> {
    let mut payload: Vec<u8> = vec![85, 170, 1, 1, 6];

    let encoded_temp = encode_temperature(cpu_temp);
    payload.push(encoded_temp.0);
    payload.push(encoded_temp.1);
    payload.push(encoded_temp.2);

    let encoded_temp = encode_temperature(gpu_temp);
    payload.push(encoded_temp.0);
    payload.push(encoded_temp.1);
    payload.push(encoded_temp.2);

    let checksum = payload.iter().fold(0u8, |acc, e| acc.wrapping_add(*e));
    payload.push(checksum);
    payload
}

fn encode_temperature(temp: &Option<f32>) -> (u8, u8, u8) {
    if let Some(temp) = temp {
        let ones = (temp / 10.0) as u8;
        let tens = (temp % 10.0) as u8;
        let tenths = ((temp * 10.0) % 10.0) as u8;
        return (ones, tens, tenths);
    }
    (238, 238, 238)
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn test_generate_payload() {
        let actual = generate_payload(&Some(24.0), &Some(16.0));
        let expected = vec![85, 170, 1, 1, 6, 2, 4, 0, 1, 6, 0, 20];
        assert_eq!(expected, actual);
    }

    #[test]
    fn test_generate_payload_with_no_gpu() {
        let actual = generate_payload(&Some(24.0), &None);
        let expected = vec![85, 170, 1, 1, 6, 2, 4, 0, 238, 238, 238, 215];
        assert_eq!(expected, actual);
    }
}
