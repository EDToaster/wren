use super::{Choice, Link, Packets, Reply, Result, err};
use btleplug::{
    api::{
        Central, CharPropFlags as Flags, Characteristic, Manager as _, Peripheral as _, ScanFilter,
        ValueNotification, WriteType,
    },
    platform::{Manager, Peripheral},
};
use futures_util::{StreamExt, stream::BoxStream};
use tokio::time::{Duration, sleep, timeout};
use uuid::Uuid;
use wren_protocol::uuid::{CONFIG_RPC_RX_UUID, CONFIG_RPC_TX_UUID, CONFIG_SERVICE_UUID};

const SERVICE: Uuid = Uuid::from_u128(CONFIG_SERVICE_UUID.as_u128());
const RX: Uuid = Uuid::from_u128(CONFIG_RPC_RX_UUID.as_u128());
const TX: Uuid = Uuid::from_u128(CONFIG_RPC_TX_UUID.as_u128());

pub async fn discover() -> Result<Vec<(Choice, super::Endpoint)>> {
    let manager = Manager::new().await.map_err(err)?;
    let adapter = manager
        .adapters()
        .await
        .map_err(err)?
        .into_iter()
        .next()
        .ok_or("No Bluetooth adapter found. Enable Bluetooth and try again.")?;
    let scan = adapter
        .start_scan(ScanFilter {
            services: vec![SERVICE],
        })
        .await;
    if scan.is_ok() {
        sleep(Duration::from_secs(3)).await;
        adapter.stop_scan().await.map_err(err)?;
    }
    // BlueZ also returns already-connected keyboards, which aren't advertising.
    let mut choices = vec![];
    for device in adapter.peripherals().await.map_err(err)? {
        let Ok(Some(props)) = device.properties().await else {
            continue;
        };
        if !props.services.contains(&SERVICE) {
            continue;
        }
        let name = props.local_name.unwrap_or_else(|| "Wren".into());
        let detail = device.id().to_string();
        choices.push((
            Choice {
                id: 0,
                name,
                link: Link::Gatt,
                detail,
            },
            super::Endpoint::Ble(device),
        ));
    }
    if choices.is_empty() {
        scan.map_err(|e| format!("Bluetooth scan failed: {e}"))?;
    }
    Ok(choices)
}

pub struct Connection {
    device: Peripheral,
    rx: Characteristic,
    tx: Characteristic,
    mode: WriteType,
    notifications: BoxStream<'static, ValueNotification>,
}

impl Connection {
    pub async fn open(device: Peripheral) -> Result<Self> {
        timeout(Duration::from_secs(12), Self::setup(device))
            .await
            .map_err(|_| "Bluetooth connection timed out. Check the keyboard and try again.")?
    }

    async fn setup(device: Peripheral) -> Result<Self> {
        if !device.is_connected().await.map_err(err)? {
            device.connect().await.map_err(err)?;
        }
        device.discover_services().await.map_err(err)?;
        let characteristics = device.characteristics();
        let get = |uuid| {
            characteristics
                .iter()
                .find(|c| c.service_uuid == SERVICE && c.uuid == uuid)
                .cloned()
                .ok_or("Missing Wren configuration characteristic")
        };
        let rx = get(RX)?;
        let tx = get(TX)?;
        let mode = if rx.properties.contains(Flags::WRITE_WITHOUT_RESPONSE) {
            WriteType::WithoutResponse
        } else if rx.properties.contains(Flags::WRITE) {
            WriteType::WithResponse
        } else {
            return Err("Wren configuration is not writable".into());
        };
        if !tx.properties.contains(Flags::NOTIFY) {
            return Err("Wren notifications unavailable".into());
        }
        let notifications = device.notifications().await.map_err(err)?;
        device.subscribe(&tx).await.map_err(err)?;
        Ok(Self {
            device,
            rx,
            tx,
            mode,
            notifications,
        })
    }

    pub async fn exchange(&mut self, msg: u8, packets: Packets) -> Result<Packets> {
        for packet in packets {
            self.device
                .write(&self.rx, &packet, self.mode)
                .await
                .map_err(err)?;
        }
        let mut reply = Reply::new(msg);
        while let Some(event) = self.notifications.next().await {
            if event.service_uuid == SERVICE && event.uuid == TX && reply.push(&event.value)? {
                return Ok(reply.packets);
            }
        }
        Err("Bluetooth keyboard disconnected".into())
    }

    pub async fn close(self) {
        // Never tear down the host's keyboard connection.
        let _ = timeout(Duration::from_secs(2), self.device.unsubscribe(&self.tx)).await;
    }
}
