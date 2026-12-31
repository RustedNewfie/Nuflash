//! Serial port discovery and deterministic ranking for ESP32 USB-UART devices.

use crate::EspError;
use serialport::{available_ports, SerialPortType};

/// Known Espressif & USB-UART bridge VIDs commonly used on ESP32 e-ink readers.
const KNOWN_ESP_USB_VIDS: [u16; 4] = [
    0x303A, // Espressif native USB Serial/JTAG (ESP32-C3 / S3)
    0x10C4, // Silicon Labs CP210x
    0x1A86, // WCH CH340 / CH343 / CH9102
    0x0403, // FTDI USB-UART
];

/// Well-known Espressif native USB Serial/JTAG PIDs for higher-confidence ranking.
const KNOWN_ESPRESSIF_PIDS: [u16; 3] = [0x1001, 0x0002, 0x4001];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedPort {
    pub name: String,
    pub product: String,
    pub vid_pid: Option<(u16, u16)>,
    pub likely_esp: bool,
}

/// Returns `true` if the USB VID belongs to Espressif or common ESP32 USB-UART bridges.
pub fn is_likely_esp_port(vid_pid: Option<(u16, u16)>) -> bool {
    match vid_pid {
        Some((vid, _)) => KNOWN_ESP_USB_VIDS.contains(&vid),
        None => false,
    }
}

/// Compute a deterministic ranking score for port discovery (higher = stronger ESP32 match).
pub fn classify_esp_port(vid_pid: Option<(u16, u16)>, product: &str) -> u8 {
    let lower = product.to_ascii_lowercase();
    let keyword_bonus: u8 = if lower.contains("espressif")
        || lower.contains("esp32")
        || lower.contains("xteink")
        || lower.contains("jtag/serial")
    {
        20
    } else if lower.contains("cp210") || lower.contains("ch34") || lower.contains("ch9102") {
        5
    } else {
        0
    };

    let vid_pid_score: u8 = match vid_pid {
        Some((0x303A, pid)) if KNOWN_ESPRESSIF_PIDS.contains(&pid) => 80,
        Some((0x303A, _)) => 70,
        Some((0x10C4, 0xEA60)) | Some((0x1A86, 0x55D4)) | Some((0x1A86, 0x7523)) => 50,
        Some((vid, _)) if KNOWN_ESP_USB_VIDS.contains(&vid) => 30,
        _ => 0,
    };

    vid_pid_score.saturating_add(keyword_bonus)
}

/// Enumerate serial ports and deterministically sort highest-confidence ESP32 devices first.
pub fn list_serial_ports() -> Result<Vec<DetectedPort>, EspError> {
    let ports = available_ports().map_err(|e| EspError::PortEnumeration(e.to_string()))?;
    let mut results = Vec::with_capacity(ports.len());
    for p in ports {
        let (product, vid_pid) = match p.port_type {
            SerialPortType::UsbPort(info) => (
                info.product
                    .unwrap_or_else(|| "USB Serial Device".to_string()),
                Some((info.vid, info.pid)),
            ),
            _ => ("Serial Port".to_string(), None),
        };
        let likely_esp = is_likely_esp_port(vid_pid);
        results.push(DetectedPort {
            name: p.port_name,
            product,
            vid_pid,
            likely_esp,
        });
    }
    sort_detected_ports(&mut results);
    Ok(results)
}

/// Deterministic sort: highest ESP32 match score first, then `likely_esp`, then port name.
pub fn sort_detected_ports(ports: &mut [DetectedPort]) {
    ports.sort_by(|a, b| {
        let sa = classify_esp_port(a.vid_pid, &a.product);
        let sb = classify_esp_port(b.vid_pid, &b.product);
        sb.cmp(&sa)
            .then_with(|| b.likely_esp.cmp(&a.likely_esp))
            .then_with(|| a.name.cmp(&b.name))
    });
}
