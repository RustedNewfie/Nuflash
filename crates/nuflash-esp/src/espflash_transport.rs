//! Live read-only hardware transport backed by the `espflash` crate
//! (phase 1: detect + identify + backup).
//!
//! Safety contract: this module never calls an espflash write, erase or
//! partition-repair API. `erase_full`, `repair_partitions` and
//! `write_segment` return an error without touching the device, so no
//! code path in this phase can modify reader flash. The espflash stub
//! loader runs from device RAM only (it is uploaded to RAM, never to
//! flash) and is required for `Flasher::read_flash`.
//!
//! espflash 4.7 API used here: `connection::Connection::new`,
//! `flasher::Flasher::connect`, `Flasher::device_info` (chip, revision,
//! flash size, MAC), `Flasher::read_flash` (stub-based, MD5-verified by
//! espflash itself, writes to a file), `Flasher::chip` and
//! `Connection::reset_after`. Serial enumeration stays on the
//! `serialport` crate (`list_serial_ports`).

use super::{identify_device_with_transport, DeviceIdentity, EspError, FlashTransport, ProbeInfo};
use espflash::connection::{Connection, ResetAfterOperation, ResetBeforeOperation};
use espflash::flasher::Flasher;
use espflash::target::Chip;
use nuflash_core::{BaudRate, ChipFamily, FlashSegment};
use serialport::{available_ports, FlowControl, SerialPortType, UsbPortInfo};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Packet size for stub flash reads (espflash CLI default).
const READ_BLOCK_BYTES: u32 = 0x1000;
/// Un-acked read packets in flight (espflash CLI default).
const READ_MAX_IN_FLIGHT: u32 = 64;

const READ_ONLY_MESSAGE: &str =
    "read-only phase 1 transport: flash writes are not enabled in this build";

/// Map an espflash chip to a Nuflash chip family. Families outside the
/// reader catalog are rejected so identify/backup never silently treat
/// an unknown device as a supported reader.
fn map_chip(chip: Chip) -> Result<ChipFamily, EspError> {
    match chip {
        Chip::Esp32c3 => Ok(ChipFamily::Esp32C3),
        Chip::Esp32s3 => Ok(ChipFamily::Esp32S3),
        Chip::Esp32s31 => Ok(ChipFamily::Esp32S31),
        other => Err(EspError::UnsupportedChip {
            chip: other.to_string(),
        }),
    }
}

/// Turn an espflash error into an actionable Nuflash error.
fn map_espflash_error(err: espflash::Error) -> EspError {
    use espflash::Error as E;
    let message = match &err {
        E::ChipDetectError(_) | E::Connection(_) => format!(
            "{err}. Could not sync with the ROM bootloader: put the reader in download mode \
             (hold BOOT while connecting USB or pressing RESET), use a data-capable USB cable, \
             close other serial tools, and retry at 115200 baud."
        ),
        E::ChipMismatch(expected, detected) => format!(
            "chip mismatch: expected {expected}, detected {detected}. \
             Select the reader profile matching the connected device."
        ),
        E::FlashConnect => format!(
            "{err}. Flash autodetection failed; reseat the USB cable and retry in download mode."
        ),
        E::DigestMismatch(_, _) => format!(
            "{err}. Read-back digest mismatch: the dump is unreliable, retry with a shorter \
             data-capable cable at 115200 baud."
        ),
        _ => err.to_string(),
    };
    EspError::Transport(message)
}

fn usb_port_info(port: &str) -> UsbPortInfo {
    if let Ok(ports) = available_ports() {
        for info in ports {
            if info.port_name == port {
                if let SerialPortType::UsbPort(usb) = info.port_type {
                    return usb;
                }
            }
        }
    }
    UsbPortInfo {
        vid: 0,
        pid: 0,
        serial_number: None,
        manufacturer: None,
        product: None,
    }
}

/// Live transport. Holds the connected `Flasher` between `connect` and
/// the read operations; dropping it closes the serial port.
#[derive(Debug, Default)]
pub struct EspflashTransport {
    flasher: Option<Flasher>,
    probe: Option<ProbeInfo>,
}

impl EspflashTransport {
    pub fn new() -> Self {
        Self::default()
    }

    fn flasher_mut(&mut self) -> Result<&mut Flasher, EspError> {
        self.flasher
            .as_mut()
            .ok_or_else(|| EspError::Transport("not connected: call connect first".to_string()))
    }
}

impl FlashTransport for EspflashTransport {
    fn connect(&mut self, port: &str, baud: BaudRate, timeout: Duration) -> Result<(), EspError> {
        let serial = serialport::new(port, 115_200)
            .flow_control(FlowControl::None)
            .timeout(timeout)
            .open_native()
            .map_err(|err| {
                EspError::Transport(format!(
                    "could not open serial port {port}: {err}. Check the reader is connected, \
                     the port is not busy in another app, and you have permission to open it \
                     (Linux: dialout group)."
                ))
            })?;
        let connection = Connection::new(
            serial,
            usb_port_info(port),
            ResetAfterOperation::HardReset,
            ResetBeforeOperation::DefaultReset,
            baud.as_u32(),
        );
        // use_stub: RAM stub required for read_flash; verify/skip only
        // affect writes, which this transport never performs.
        let mut flasher =
            Flasher::connect(connection, true, false, true, None, Some(baud.as_u32()))
                .map_err(map_espflash_error)?;
        let info = flasher.device_info().map_err(map_espflash_error)?;
        let probe = ProbeInfo {
            chip: map_chip(info.chip)?,
            flash_size_bytes: info.flash_size.size(),
            jedec_id: 0,
            mac_address: info.mac_address,
            chip_revision: info.revision,
        };
        self.probe = Some(probe);
        self.flasher = Some(flasher);
        Ok(())
    }

    fn probe(&mut self) -> Result<ProbeInfo, EspError> {
        if let Some(probe) = &self.probe {
            return Ok(probe.clone());
        }
        let flasher = self.flasher_mut()?;
        let info = flasher.device_info().map_err(map_espflash_error)?;
        let probe = ProbeInfo {
            chip: map_chip(info.chip)?,
            flash_size_bytes: info.flash_size.size(),
            jedec_id: 0,
            mac_address: info.mac_address,
            chip_revision: info.revision,
        };
        self.probe = Some(probe.clone());
        Ok(probe)
    }

    fn erase_full(&mut self) -> Result<(), EspError> {
        Err(EspError::Transport(READ_ONLY_MESSAGE.to_string()))
    }

    fn repair_partitions(&mut self) -> Result<(), EspError> {
        Err(EspError::Transport(READ_ONLY_MESSAGE.to_string()))
    }

    fn write_segment(&mut self, _segment: &FlashSegment, _data: &[u8]) -> Result<(), EspError> {
        Err(EspError::Transport(READ_ONLY_MESSAGE.to_string()))
    }

    fn read_region(&mut self, offset: u32, length: u32) -> Result<Vec<u8>, EspError> {
        if length == 0 {
            return Ok(Vec::new());
        }
        // espflash read_flash streams to a file and verifies the stub's
        // MD5 digest internally; read into a unique temp file and hand
        // the bytes to the chunked backup pipeline (which hashes
        // SHA-256 and writes atomically). Chunked callers pass 64 KiB
        // regions, so this never buffers a full dump.
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let tmp: PathBuf = std::env::temp_dir().join(format!(
            ".nuflash-read-{}-{nanos}-{offset:x}.bin",
            std::process::id()
        ));
        let result = (|| -> Result<Vec<u8>, EspError> {
            self.flasher_mut()?
                .read_flash(
                    offset,
                    length,
                    READ_BLOCK_BYTES,
                    READ_MAX_IN_FLIGHT,
                    tmp.clone(),
                )
                .map_err(map_espflash_error)?;
            let bytes = fs::read(&tmp)?;
            if bytes.len() != length as usize {
                return Err(EspError::Transport(format!(
                    "short flash read at {offset:#x}: expected {length} B, got {} B",
                    bytes.len()
                )));
            }
            Ok(bytes)
        })();
        let _ = fs::remove_file(&tmp);
        result
    }

    fn hard_reset(&mut self) -> Result<(), EspError> {
        let flasher = self.flasher_mut()?;
        let chip = flasher.chip();
        flasher
            .connection()
            .reset_after(true, chip)
            .map_err(map_espflash_error)
    }
}

/// Identify the reader on `port` (read-only): chip, flash size, MAC,
/// revision and partition table.
pub fn identify_device(port: &str, baud: BaudRate) -> Result<DeviceIdentity, EspError> {
    let mut transport = EspflashTransport::new();
    identify_device_with_transport(&mut transport, port, baud)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_mapping_covers_catalog_and_rejects_others() {
        assert_eq!(map_chip(Chip::Esp32c3).unwrap(), ChipFamily::Esp32C3);
        assert_eq!(map_chip(Chip::Esp32s3).unwrap(), ChipFamily::Esp32S3);
        assert_eq!(map_chip(Chip::Esp32s31).unwrap(), ChipFamily::Esp32S31);
        assert!(matches!(
            map_chip(Chip::Esp32),
            Err(EspError::UnsupportedChip { .. })
        ));
        assert!(matches!(
            map_chip(Chip::Esp32c6),
            Err(EspError::UnsupportedChip { .. })
        ));
    }

    #[test]
    fn write_paths_are_refused_without_a_device() {
        let mut transport = EspflashTransport::new();
        assert!(transport.erase_full().is_err());
        assert!(transport.repair_partitions().is_err());
        let segment = FlashSegment {
            label: "app0".to_string(),
            offset: 0x10000,
            size_bytes: 1,
            filename: "app0.bin".to_string(),
        };
        assert!(transport.write_segment(&segment, &[0xE9]).is_err());
        assert!(transport.probe().is_err());
        assert!(transport.read_region(0, 0).unwrap().is_empty());
    }

    #[test]
    fn error_mapping_is_actionable() {
        let err = map_espflash_error(espflash::Error::FlashConnect);
        assert!(err.to_string().contains("download mode"), "{err}");
        let err = map_espflash_error(espflash::Error::ChipMismatch(
            "esp32c3".into(),
            "esp32s3".into(),
        ));
        assert!(err.to_string().contains("esp32s3"), "{err}");
    }
}
