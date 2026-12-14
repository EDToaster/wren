use super::{Choice, IO_TIMEOUT, Link, Packets, Reply, Result, err};
use hidapi::{BusType, HidApi, HidDevice};
use std::{
    ffi::CString,
    sync::{Arc, Mutex},
    time::Instant,
};
use wren_protocol::{
    USB_PID, USB_RAW_HID_REPORT_SIZE as SIZE, USB_RAW_HID_USAGE, USB_RAW_HID_USAGE_PAGE, USB_VID,
};

// firmware/src/usb.rs: only HOGP multiplexes RPC with keyboard/consumer reports.
const VENDOR_ID: u8 = 3;

pub struct Endpoint {
    path: CString,
    link: Link,
}

fn enumerate() -> Result<HidApi> {
    let mut api = HidApi::new().map_err(err)?;
    api.add_devices(USB_VID, USB_PID).map_err(err)?;
    Ok(api)
}

fn link(d: &hidapi::DeviceInfo) -> Option<Link> {
    if d.vendor_id() != USB_VID
        || d.product_id() != USB_PID
        || d.usage_page() != USB_RAW_HID_USAGE_PAGE
        || d.usage() != USB_RAW_HID_USAGE
    {
        return None;
    }
    match d.bus_type() {
        BusType::Usb => Some(Link::Usb),
        BusType::Bluetooth => Some(Link::Bluetooth),
        _ => None,
    }
}

pub fn discover() -> Result<Vec<(Choice, super::Endpoint)>> {
    let api = enumerate()?;
    Ok(api
        .device_list()
        .filter_map(|d| {
            let link = link(d)?;
            let name = d.product_string().unwrap_or("Wren").to_owned();
            let detail = d
                .serial_number()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| d.path().to_string_lossy().into_owned());
            Some((
                Choice {
                    id: 0,
                    name,
                    link,
                    detail,
                },
                super::Endpoint::Hid(Endpoint {
                    path: d.path().to_owned(),
                    link,
                }),
            ))
        })
        .collect())
}

impl Endpoint {
    pub fn open(self) -> Result<Connection> {
        // A hidraw node can be reused between discovery and selection.
        let api = enumerate()?;
        let device = api
            .device_list()
            .find(|d| {
                d.path() == self.path.as_c_str()
                    && matches!(
                        (link(d), self.link),
                        (Some(Link::Usb), Link::Usb) | (Some(Link::Bluetooth), Link::Bluetooth)
                    )
            })
            .ok_or("Wren is no longer available. Scan again.")?;
        let handle = device.open_device(&api).map_err(|e| {
            format!("Could not open Wren: {e}\nCheck HID permissions or use Direct BLE.")
        })?;
        Ok(Connection {
            handle: Arc::new(Mutex::new(handle)),
            bluetooth: matches!(self.link, Link::Bluetooth),
        })
    }
}

pub struct Connection {
    handle: Arc<Mutex<HidDevice>>,
    bluetooth: bool,
}

fn input(report: &[u8], bluetooth: bool) -> Option<&[u8]> {
    let packet = if bluetooth {
        report.strip_prefix(&[VENDOR_ID])?
    } else {
        report
    };
    (packet.len() == SIZE).then_some(packet)
}

impl Connection {
    pub async fn exchange(&self, msg: u8, packets: Packets) -> Result<Packets> {
        let handle = self.handle.clone();
        let bluetooth = self.bluetooth;
        tauri::async_runtime::spawn_blocking(move || {
            let device = handle.lock().map_err(|_| "HID connection unavailable")?;
            let mut report = [0; SIZE + 1];
            // HIDAPI always requires a leading ID byte on output, including zero.
            report[0] = if bluetooth { VENDOR_ID } else { 0 };
            for packet in packets {
                report[1..].copy_from_slice(&packet);
                if device.write(&report).map_err(err)? != report.len() {
                    return Err("Incomplete HID write".into());
                }
            }
            let deadline = Instant::now() + IO_TIMEOUT;
            let mut reply = Reply::new(msg);
            while Instant::now() < deadline {
                let len = device.read_timeout(&mut report, 100).map_err(err)?;
                if let Some(packet) = input(&report[..len], bluetooth)
                    && reply.push(packet)?
                {
                    return Ok(reply.packets);
                }
            }
            Err("No HID response from Wren".into())
        })
        .await
        .map_err(err)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_input_never_forwards_other_collections() {
        let mut report = [0; SIZE + 1];
        for id in [0, 1, 2, 4] {
            report[0] = id;
            assert!(input(&report, true).is_none());
        }
        report[0] = VENDOR_ID;
        assert_eq!(input(&report, true), Some(&report[1..]));
        assert!(input(&report[..SIZE], true).is_none());
        assert_eq!(input(&report[..SIZE], false), Some(&report[..SIZE]));
    }
}
