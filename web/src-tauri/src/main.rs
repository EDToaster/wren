#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ble;
mod hid;

use serde::Serialize;
use std::time::Duration;
use tauri::State;
use tokio::{sync::Mutex, time::timeout};
use wren_protocol::{
    ChunkHeader, FrameReassembler, MAX_CHUNKS, USB_RAW_HID_REPORT_SIZE, decode_rpc_request, framing,
};

type Result<T> = std::result::Result<T, String>;
type Packets = Vec<Vec<u8>>;
const IO_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Link {
    Usb,
    Bluetooth,
    Gatt,
}

#[derive(Serialize)]
struct Choice {
    id: u32,
    name: String,
    link: Link,
    detail: String,
}

enum Endpoint {
    Hid(hid::Endpoint),
    Ble(btleplug::platform::Peripheral),
}

enum Session {
    Hid(hid::Connection),
    Ble(Box<ble::Connection>),
}

#[derive(Default)]
struct Desktop {
    next_id: u32,
    choices: Vec<(u32, Endpoint)>,
    active: Option<(u32, Session)>,
}

impl Desktop {
    async fn close(&mut self) {
        self.choices.clear();
        if let Some((_, Session::Ble(connection))) = self.active.take() {
            connection.close().await;
        }
    }
}

type AppState<'a> = State<'a, Mutex<Desktop>>;

// Keep paths and OS handles in Rust. A picker ID is valid for one discovery only.
#[tauri::command]
async fn discover(state: AppState<'_>, kind: String) -> Result<Vec<Choice>> {
    let mut state = state.lock().await;
    state.close().await;
    let devices = match kind.as_str() {
        "hid" => tauri::async_runtime::spawn_blocking(hid::discover)
            .await
            .map_err(err)??,
        "ble" => timeout(Duration::from_secs(10), ble::discover())
            .await
            .map_err(|_| "Bluetooth scan timed out. Check Bluetooth permissions.")??,
        _ => return Err("Unknown connection type".into()),
    };
    let mut choices = Vec::new();
    for (mut choice, endpoint) in devices {
        state.next_id = state.next_id.wrapping_add(1);
        choice.id = state.next_id;
        state.choices.push((choice.id, endpoint));
        choices.push(choice);
    }
    Ok(choices)
}

#[tauri::command]
async fn open_device(state: AppState<'_>, id: u32) -> Result<()> {
    let mut state = state.lock().await;
    let (_, endpoint) = state
        .choices
        .drain(..)
        .find(|(key, _)| *key == id)
        .ok_or("Device selection expired. Scan again.")?;
    let session = match endpoint {
        Endpoint::Hid(endpoint) => Session::Hid(
            tauri::async_runtime::spawn_blocking(move || endpoint.open())
                .await
                .map_err(err)??,
        ),
        Endpoint::Ble(device) => Session::Ble(Box::new(ble::Connection::open(device).await?)),
    };
    state.active = Some((id, session));
    Ok(())
}

// Accept only one well-formed configuration RPC, never arbitrary HID reports.
fn validate(packets: &[Vec<u8>], hid: bool) -> Result<u8> {
    if packets.is_empty() || packets.len() > MAX_CHUNKS {
        return Err("Invalid packet count".into());
    }
    let mut decoder: FrameReassembler = FrameReassembler::new();
    for (index, packet) in packets.iter().enumerate() {
        let (header, _) = ChunkHeader::parse(packet).map_err(err)?;
        let valid_size = if hid {
            packet.len() == USB_RAW_HID_REPORT_SIZE
        } else {
            packet.len() == framing::CHUNK_HEADER_SIZE + usize::from(header.payload_len)
                && packet.len() <= framing::ble_chunk_size(framing::BLE_DEFAULT_ATT_MTU)
        };
        if !valid_size
            || usize::from(header.seq) != index
            || usize::from(header.total_chunks) != packets.len()
        {
            return Err("Invalid Wren frame".into());
        }
        if let Some((id, payload)) = decoder.push(packet).map_err(err)? {
            decode_rpc_request(payload).map_err(err)?;
            return Ok(id);
        }
    }
    Err("Incomplete request".into())
}

struct Reply {
    id: u8,
    packets: Packets,
}

impl Reply {
    fn new(id: u8) -> Self {
        Self {
            id,
            packets: vec![],
        }
    }

    fn push(&mut self, packet: &[u8]) -> Result<bool> {
        if packet.first() != Some(&self.id) {
            return Ok(false);
        }
        let (header, _) = ChunkHeader::parse(packet).map_err(err)?;
        if usize::from(header.seq) != self.packets.len() {
            return Err("Missing Wren response packet".into());
        }
        self.packets.push(packet.to_vec());
        Ok(header.is_last())
    }
}

#[tauri::command]
async fn exchange(state: AppState<'_>, id: u32, packets: Packets) -> Result<Packets> {
    let mut state = state.lock().await;
    let (_, session) = state
        .active
        .as_mut()
        .filter(|(key, _)| *key == id)
        .ok_or("Connection closed")?;
    let msg = validate(&packets, matches!(session, Session::Hid(_)))?;
    timeout(IO_TIMEOUT, async {
        match session {
            Session::Hid(hid) => hid.exchange(msg, packets).await,
            Session::Ble(ble) => ble.exchange(msg, packets).await,
        }
    })
    .await
    .map_err(|_| "Wren did not respond. Check the connection and try again.")?
}

#[tauri::command]
async fn close_device(state: AppState<'_>, id: u32) -> Result<()> {
    let mut state = state.lock().await;
    if state.active.as_ref().is_some_and(|(key, _)| *key == id)
        || state.choices.iter().any(|(key, _)| *key == id)
    {
        state.close().await;
    }
    Ok(())
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn main() {
    hidapi::HidApi::disable_device_discovery();
    tauri::Builder::default()
        .manage(Mutex::new(Desktop::default()))
        .invoke_handler(tauri::generate_handler![
            discover,
            open_device,
            exchange,
            close_device
        ])
        .run(tauri::generate_context!())
        .expect("could not run Wren Configurator");
}

#[cfg(test)]
mod tests {
    use super::*;
    use wren_protocol::{
        RpcRequest, RpcResponse, decode_rpc_response, encode_chunks, encode_rpc_request,
    };

    fn request(msg: u8, rpc: RpcRequest) -> Packets {
        let mut buf = [0; 512];
        let payload = encode_rpc_request(&rpc, &mut buf).unwrap();
        let mut packets = vec![];
        encode_chunks(msg, payload, 20, |p| packets.push(p.to_vec())).unwrap();
        packets
    }

    #[test]
    fn validates_rpc_and_link_specific_padding() {
        let mut packets = request(42, RpcRequest::GetDeviceInfo);
        assert_eq!(validate(&packets, false), Ok(42));
        assert!(validate(&packets, true).is_err());
        packets[0].resize(64, 0);
        assert_eq!(validate(&packets, true), Ok(42));
        assert!(validate(&packets, false).is_err());
        packets[0][4] = 0xff;
        assert!(validate(&packets, true).is_err());
    }

    #[test]
    fn accepts_only_ordered_replies_for_current_request() {
        let mut reply = Reply::new(7);
        assert!(!reply.push(&[6, 0, 1, 1, 0]).unwrap());
        assert!(!reply.push(&[7, 0, 2, 1, 1]).unwrap());
        assert!(reply.push(&[7, 0, 2, 1, 1]).is_err());
        assert!(reply.push(&[7, 1, 2, 1, 2]).unwrap());
        assert_eq!(reply.packets.len(), 2);
    }

    #[tokio::test]
    #[ignore = "requires a single connected Wren keyboard; reads info and status only"]
    async fn connected_ble_read_only() {
        use btleplug::api::Peripheral as _;
        let mut found = ble::discover().await.unwrap();
        assert_eq!(found.len(), 1);
        let Endpoint::Ble(device) = found.pop().unwrap().1 else {
            unreachable!()
        };
        assert!(
            device.is_connected().await.unwrap(),
            "only test an existing connection"
        );
        let mut link = ble::Connection::open(device.clone()).await.unwrap();
        for (id, rpc) in [(1, RpcRequest::GetDeviceInfo), (2, RpcRequest::GetStatus)] {
            let packets = request(id, rpc);
            let msg = validate(&packets, false).unwrap();
            let frames = timeout(IO_TIMEOUT, link.exchange(msg, packets))
                .await
                .unwrap()
                .unwrap();
            let mut decoder: FrameReassembler = FrameReassembler::new();
            let mut valid = false;
            for frame in frames {
                if let Some((msg, body)) = decoder.push(&frame).unwrap() {
                    valid = matches!(
                        (msg, decode_rpc_response(body).unwrap()),
                        (1, RpcResponse::DeviceInfo(_)) | (2, RpcResponse::Status(_))
                    );
                }
            }
            assert!(valid);
        }
        link.close().await;
        assert!(device.is_connected().await.unwrap());
    }
}
