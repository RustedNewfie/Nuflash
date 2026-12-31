//! Live hardware transport backed by the `espflash` crate
//! (phase 1: detect + identify + backup; phase 2: guarded flash).
//!
//! Safety contract: `write_segment` writes exactly one segment via
//! espflash (which erases only the sectors that segment overwrites);
//! the backup/identify/chip/partition guardrails live in
//! `execute_flash_guarded`, and read-back verification there is
//! mandatory. `erase_full` and `repair_partitions` still return an
//! error without touching the device — full erase and partition
//! repair are a later phase. The espflash stub loader runs from
//! device RAM only (uploaded to RAM, never to flash) and is required
//! for `Flasher::read_flash`.
//!
//! espflash 4.7 API used here: `connection::Connection::new`,
//! `flasher::Flasher::connect` (stub on, `verify: true` so espflash
//! MD5-verifies each written segment, `skip: false` so identical
//! segments are never silently skipped), `Flasher::device_info`
//! (chip, revision, flash size, MAC), `Flasher::write_bin_to_flash`
//! with a `target::ProgressCallbacks` sink, `Flasher::read_flash`
//! (stub-based, MD5-verified by espflash itself, writes to a file),
//! `Flasher::chip` and `Connection::reset_after`. Serial enumeration
//! stays on the `serialport` crate (`list_serial_ports`).
//!
//! Not yet hardware-verified: the first real flash on each reader
//! family is a test and must follow a verified full backup.

use super::{
    identify_device_with_transport_cancellable, DeviceIdentity, EspError, FlashTransport,
    ProbeInfo, SecurityState, TempFileGuard, TransportErrorKind,
};
use espflash::connection::{Connection, ResetAfterOperation, ResetBeforeOperation};
use espflash::flasher::Flasher;
use espflash::target::Chip;
use nuflash_core::{BaudRate, ChipFamily, FlashSegment};
use serialport::{available_ports, FlowControl, SerialPortType, UsbPortInfo};
use std::fs::{self, OpenOptions};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static READ_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Packet size for stub flash reads (espflash CLI default).
const READ_BLOCK_BYTES: u32 = 0x1000;
/// Un-acked read packets in flight (espflash CLI default).
const READ_MAX_IN_FLIGHT: u32 = 64;

const ERASE_REFUSED_MESSAGE: &str =
    "full flash erase is not enabled in this phase; segment writes erase only the sectors they overwrite";
const REPAIR_REFUSED_MESSAGE: &str =
    "partition repair is not enabled in this phase; restore a verified full backup instead";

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
    // Classify by espflash variant, not message text (NL2-12).
    // Inner connection errors are boxed behind `Connection(..)` by
    // espflash (private type), so they classify as Sync unless the
    // boxed source downcasts to a permission-denied io error.
    let kind = match &err {
        E::ChipDetectError(_) => TransportErrorKind::Sync,
        E::Connection(source) => {
            if source
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::PermissionDenied)
            {
                TransportErrorKind::PermissionDenied
            } else {
                TransportErrorKind::Sync
            }
        }
        E::ChipMismatch(_, _) => TransportErrorKind::ChipMismatch,
        E::FlashConnect | E::UnsupportedFlash(_) => TransportErrorKind::FlashConnect,
        E::DigestMismatch(_, _) | E::VerifyFailed => TransportErrorKind::DigestMismatch,
        E::SecureDownloadBootloaderProtection => TransportErrorKind::SecureDownload,
        E::SerialNotFound(_) | E::NoSerial | E::SerialNotSelected => {
            TransportErrorKind::Disconnected
        }
        E::TimedOutWaitingForEfuseController => TransportErrorKind::Timeout,
        _ => TransportErrorKind::Other,
    };
    EspError::TransportKind { kind, message }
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

/// Session mode: read-only transports refuse writes by
/// construction, not by convention (NL2-07).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransportMode {
    ReadOnly,
    ReadWrite,
}

/// Explicit session state: `connect` may only run from
/// `Disconnected`; baud fallback / read retry go through
/// `disconnect`/`reconnect` first (NL2-07).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionState {
    Disconnected,
    Connected,
}

/// Live transport. Holds the connected `Flasher` between `connect` and
/// the flash/read operations; dropping it closes the serial port.
#[derive(Debug)]
pub struct EspflashTransport {
    flasher: Option<Flasher>,
    probe: Option<ProbeInfo>,
    reset_after: ResetAfterOperation,
    mode: TransportMode,
    state: SessionState,
    last_connect: Option<(String, BaudRate, Duration)>,
    read_temp: Option<(PathBuf, TempFileGuard)>,
}

impl Default for EspflashTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl EspflashTransport {
    /// Transport configured for mutating flashes (allows `hard_reset` after completion).
    pub fn new() -> Self {
        Self {
            flasher: None,
            probe: None,
            reset_after: ResetAfterOperation::HardReset,
            mode: TransportMode::ReadWrite,
            state: SessionState::Disconnected,
            last_connect: None,
            read_temp: None,
        }
    }

    /// Transport configured for read-only identification and backup sessions
    /// (`ResetAfterOperation::NoReset`, so probing/backing up never resets the
    /// board; `write_segment`/`erase_full`/`repair_partitions`/`hard_reset`
    /// refuse with a guardrail error even if a probe is cached).
    pub fn new_readonly() -> Self {
        Self {
            flasher: None,
            probe: None,
            reset_after: ResetAfterOperation::NoReset,
            mode: TransportMode::ReadOnly,
            state: SessionState::Disconnected,
            last_connect: None,
            read_temp: None,
        }
    }

    fn flasher_mut(&mut self) -> Result<&mut Flasher, EspError> {
        self.flasher
            .as_mut()
            .ok_or_else(|| EspError::Transport("not connected: call connect first".to_string()))
    }

    fn refuse_if_readonly(&self, operation: &str) -> Result<(), EspError> {
        if self.mode == TransportMode::ReadOnly {
            return Err(EspError::Guardrail(format!(
                "{operation} refused: this is a read-only transport session \
                 (identify/backup never write or reset the reader)"
            )));
        }
        Ok(())
    }

    fn validate_write_preconditions(
        &self,
        segment: &FlashSegment,
        data: &[u8],
    ) -> Result<(), EspError> {
        self.refuse_if_readonly("write_segment")?;
        if self.probe.is_none() {
            return Err(EspError::Guardrail(
                "device not identified in this session; connect and probe before writing"
                    .to_string(),
            ));
        }
        if data.len() != segment.size_bytes as usize {
            return Err(EspError::Guardrail(format!(
                "segment '{}' payload {} B does not match planned size {} B",
                segment.label,
                data.len(),
                segment.size_bytes
            )));
        }
        Ok(())
    }

    /// Query security state (NL2-09). Failure to answer is reported
    /// as unknown (`None`) rather than failing identify: chip
    /// families differ in security-info support, and the executor
    /// logs the unknown instead of blocking recovery.
    fn query_security(flasher: &mut Flasher) -> Option<SecurityState> {
        let secure_download_mode = flasher.secure_download_mode();
        match flasher.security_info() {
            Ok(info) => Some(SecurityState {
                secure_boot_enabled: info.flags & (1 << 0) != 0,
                flash_encryption_enabled: !info.flash_crypt_cnt.count_ones().is_multiple_of(2),
                secure_download_mode: secure_download_mode || info.flags & (1 << 2) != 0,
            }),
            Err(err) => {
                log::warn!("security_info query failed ({err}); security state unknown");
                if secure_download_mode {
                    Some(SecurityState {
                        secure_boot_enabled: false,
                        flash_encryption_enabled: false,
                        secure_download_mode: true,
                    })
                } else {
                    None
                }
            }
        }
    }

    fn probe_from_flasher(flasher: &mut Flasher) -> Result<ProbeInfo, EspError> {
        let info = flasher.device_info().map_err(map_espflash_error)?;
        let security = Self::query_security(flasher);
        Ok(ProbeInfo {
            chip: map_chip(info.chip)?,
            flash_size_bytes: info.flash_size.size(),
            jedec_id: 0,
            mac_address: info.mac_address,
            chip_revision: info.revision,
            security,
        })
    }
}

impl FlashTransport for EspflashTransport {
    fn connect(&mut self, port: &str, baud: BaudRate, timeout: Duration) -> Result<(), EspError> {
        if self.state == SessionState::Connected {
            return Err(EspError::Guardrail(
                "already connected; disconnect before reconnecting".to_string(),
            ));
        }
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
            self.reset_after,
            ResetBeforeOperation::DefaultReset,
            baud.as_u32(),
        );
        // use_stub: RAM stub required for read_flash. verify=true makes
        // espflash MD5-verify every written segment; skip=false means
        // identical segments are rewritten, never silently skipped.
        // Both flags affect writes only, so read-only flows are
        // unchanged.
        // Note: Flasher::connect applies espflash's own internal
        // per-command timeouts (3 s sync default) regardless of the
        // serial timeout above (NL2-06, documented in USER_GUIDE).
        let mut flasher =
            Flasher::connect(connection, true, true, false, None, Some(baud.as_u32()))
                .map_err(map_espflash_error)?;
        let probe = Self::probe_from_flasher(&mut flasher)?;
        self.probe = Some(probe);
        self.flasher = Some(flasher);
        self.state = SessionState::Connected;
        self.last_connect = Some((port.to_string(), baud, timeout));
        Ok(())
    }

    fn disconnect(&mut self) {
        self.flasher = None;
        self.probe = None;
        self.state = SessionState::Disconnected;
    }

    fn reconnect(&mut self) -> Result<(), EspError> {
        let Some((port, baud, timeout)) = self.last_connect.clone() else {
            return Err(EspError::Transport(
                "cannot reconnect: never connected".to_string(),
            ));
        };
        let previous = self.probe.clone();
        self.disconnect();
        self.connect(&port, baud, timeout)?;
        if let (Some(prev), Some(now)) = (previous, self.probe.clone()) {
            if prev.chip != now.chip
                || prev.flash_size_bytes != now.flash_size_bytes
                || (prev.mac_address.is_some()
                    && now.mac_address.is_some()
                    && prev.mac_address != now.mac_address)
            {
                self.disconnect();
                return Err(EspError::Guardrail(
                    "device identity changed across reconnect; refusing to continue".to_string(),
                ));
            }
        }
        Ok(())
    }

    fn is_readonly(&self) -> bool {
        self.mode == TransportMode::ReadOnly
    }

    fn probe(&mut self) -> Result<ProbeInfo, EspError> {
        if self.state == SessionState::Connected {
            if let Some(probe) = &self.probe {
                return Ok(probe.clone());
            }
        }
        let flasher = self.flasher_mut()?;
        let probe = Self::probe_from_flasher(flasher)?;
        self.probe = Some(probe.clone());
        Ok(probe)
    }

    fn erase_full(&mut self) -> Result<(), EspError> {
        self.refuse_if_readonly("erase_full")?;
        Err(EspError::Guardrail(ERASE_REFUSED_MESSAGE.to_string()))
    }

    fn repair_partitions(&mut self) -> Result<(), EspError> {
        self.refuse_if_readonly("repair_partitions")?;
        Err(EspError::Guardrail(REPAIR_REFUSED_MESSAGE.to_string()))
    }

    fn write_segment(&mut self, segment: &FlashSegment, data: &[u8]) -> Result<(), EspError> {
        self.validate_write_preconditions(segment, data)?;
        let mut progress = WriteProgress::default();
        self.flasher_mut()?
            .write_bin_to_flash(segment.offset, data, &mut progress)
            .map_err(map_espflash_error)
    }

    /// Delegate to `write_bin_to_flash` while logging the scaled per-segment
    /// timeout budget (`espflash 4.7`'s `Flasher`/`Connection` API does not expose
    /// a runtime timeout setter after `Flasher::connect`).
    fn write_segment_with_timeout(
        &mut self,
        segment: &FlashSegment,
        data: &[u8],
        timeout: Duration,
    ) -> Result<(), EspError> {
        self.validate_write_preconditions(segment, data)?;
        log::debug!(
            "writing segment '{}' @ {:#x} ({} B, computed budget {}s)",
            segment.label,
            segment.offset,
            data.len(),
            timeout.as_secs()
        );
        self.write_segment(segment, data)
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
        // One private temp file reused for every chunk read in the
        // session (espflash truncates it per read_flash call), so a
        // 16 MiB backup no longer creates hundreds of temp files
        // (NL2-11). Unix mode is 0o600 from creation; on Windows the
        // file inherits the temp directory ACL (documented residual).
        if self.read_temp.is_none() {
            self.read_temp = Some(create_private_read_temp_file(offset)?);
        }
        let tmp = self
            .read_temp
            .as_ref()
            .map(|(path, _)| path.clone())
            .expect("read temp just created");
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
    }

    fn hard_reset(&mut self) -> Result<(), EspError> {
        self.refuse_if_readonly("hard_reset")?;
        if self.reset_after == ResetAfterOperation::NoReset {
            return Err(EspError::Guardrail(
                "hard_reset refused: transport configured with NoReset".to_string(),
            ));
        }
        let flasher = self.flasher_mut()?;
        let chip = flasher.chip();
        flasher
            .connection()
            .reset_after(true, chip)
            .map_err(map_espflash_error)
    }
}

/// espflash progress sink for segment writes. The guarded state
/// machine emits per-segment Writing/Verifying events; this sink logs
/// byte-level progress (and espflash's own MD5 verify phase) without
/// inventing a second progress channel. A single segment write is one
/// blocking espflash call and cannot be cancelled mid-segment.
#[derive(Debug, Default)]
struct WriteProgress {
    addr: u32,
    total: usize,
}

impl espflash::target::ProgressCallbacks for WriteProgress {
    fn init(&mut self, addr: u32, total: usize) {
        self.addr = addr;
        self.total = total;
        log::info!("writing {total} B @ {addr:#x}");
    }
    fn update(&mut self, current: usize) {
        log::debug!("write @ {:#x}: {current}/{} B", self.addr, self.total);
    }
    fn verifying(&mut self) {
        log::info!("espflash MD5-verifying segment @ {:#x}", self.addr);
    }
    fn finish(&mut self, skipped: bool) {
        log::info!("write @ {:#x} finished (skipped={skipped})", self.addr);
    }
}

/// Identify the reader on `port` (read-only): chip, flash size, MAC,
/// revision and partition table.
pub fn identify_device(port: &str, baud: BaudRate) -> Result<DeviceIdentity, EspError> {
    let cancel = AtomicBool::new(false);
    identify_device_with_cancel(port, baud, &cancel)
}

/// Identify the reader on `port` (read-only) while polling `cancel` between stages.
pub fn identify_device_with_cancel(
    port: &str,
    baud: BaudRate,
    cancel: &AtomicBool,
) -> Result<DeviceIdentity, EspError> {
    let mut transport = EspflashTransport::new_readonly();
    identify_device_with_transport_cancellable(&mut transport, port, baud, cancel)
}

fn create_private_read_temp_file(offset: u32) -> io::Result<(PathBuf, TempFileGuard)> {
    let dir = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0u32..16 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let seq = READ_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!(".nuflash-read-{pid}-{nanos}-{seq}-{offset:x}.bin"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(_file) => return Ok((candidate.clone(), TempFileGuard::new(candidate))),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique temp file for flash read",
    ))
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
    fn erase_and_repair_stay_refused_and_write_needs_identified_device() {
        let mut transport = EspflashTransport::new();
        assert_eq!(transport.reset_after, ResetAfterOperation::HardReset);
        assert!(matches!(
            transport.erase_full(),
            Err(EspError::Guardrail(_))
        ));
        assert!(matches!(
            transport.repair_partitions(),
            Err(EspError::Guardrail(_))
        ));
        let segment = FlashSegment {
            label: "app0".to_string(),
            offset: 0x10000,
            size_bytes: 1,
            filename: "app0.bin".to_string(),
        };
        // No device identified this session: write refuses before any
        // serial access.
        assert!(matches!(
            transport.write_segment(&segment, &[0xE9]),
            Err(EspError::Guardrail(_))
        ));
        assert!(matches!(
            transport.write_segment_with_timeout(&segment, &[0xE9], Duration::from_secs(30)),
            Err(EspError::Guardrail(_))
        ));
        assert!(transport.probe().is_err());
        assert!(transport.read_region(0, 0).unwrap().is_empty());

        let mut ro = EspflashTransport::new_readonly();
        assert_eq!(ro.reset_after, ResetAfterOperation::NoReset);
        assert!(ro.is_readonly());
        // NL2-07: read-only refuses write/reset even with a cached probe.
        ro.probe = Some(ProbeInfo {
            chip: ChipFamily::Esp32C3,
            flash_size_bytes: 16 * 1024 * 1024,
            jedec_id: 0,
            mac_address: None,
            chip_revision: None,
            security: Some(SecurityState::default()),
        });
        ro.state = SessionState::Connected;
        assert!(matches!(
            ro.write_segment(&segment, &[0xE9]),
            Err(EspError::Guardrail(_))
        ));
        assert!(matches!(ro.hard_reset(), Err(EspError::Guardrail(_))));
        assert!(matches!(ro.erase_full(), Err(EspError::Guardrail(_))));
        // Double-connect is refused while connected.
        assert!(matches!(
            ro.connect("/dev/ttyACM0", BaudRate::B115200, Duration::from_secs(5)),
            Err(EspError::Guardrail(_))
        ));
        ro.disconnect();
        assert_eq!(ro.state, SessionState::Disconnected);
        assert!(ro.probe.is_none());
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

    #[test]
    fn create_private_read_temp_file_is_unique_restricted_and_raii_cleaned() {
        let (path1, guard1) = create_private_read_temp_file(0x1000).unwrap();
        let (path2, guard2) = create_private_read_temp_file(0x1000).unwrap();
        assert_ne!(path1, path2);
        assert!(path1.exists());
        assert!(path2.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path1).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        drop(guard1);
        drop(guard2);
        assert!(!path1.exists());
        assert!(!path2.exists());
    }
}
