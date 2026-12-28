use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use oxium_protocol::PlatformKind;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use thiserror::Error;

static IN_PROCESS_LEASES: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn process_lease_table() -> &'static Mutex<HashSet<String>> {
    IN_PROCESS_LEASES.get_or_init(|| Mutex::new(HashSet::new()))
}

#[derive(Error, Debug)]
pub enum PoolError {
    #[error("no available {platform:?} device became free within {waited_ms}ms (candidates={candidates:?})")]
    Exhausted {
        platform: PlatformKind,
        candidates: Vec<String>,
        waited_ms: u64,
    },
    #[error("failed to manage device lease directory {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LeaseFileRecord {
    pid: u32,
    device_id: String,
    platform: PlatformKind,
    worker_label: String,
    acquired_unix_ms: u64,
}

/// Coordinates exclusive, collision-free device & simulator leases across both multi-threaded
/// runners (`Vitest` threads / Tokio tasks) and multi-process runners (`pytest -n auto` / `vitest --pool=forks`).
#[derive(Clone, Debug)]
pub struct DevicePool {
    lease_dir: PathBuf,
}

impl Default for DevicePool {
    fn default() -> Self {
        Self::new(".oxium-cache/device-leases")
    }
}

impl DevicePool {
    pub fn new(lease_dir: impl Into<PathBuf>) -> Self {
        Self {
            lease_dir: lease_dir.into(),
        }
    }

    pub fn lease_dir(&self) -> &Path {
        &self.lease_dir
    }

    /// Acquires an exclusive lease over the first free candidate device ID (e.g. `["emulator-5554", "emulator-5556"]`
    /// or booted iOS Simulator UDIDs), waiting up to `timeout_ms` if all devices are currently busy.
    pub async fn acquire_any(
        &self,
        platform: PlatformKind,
        candidates: &[String],
        worker_label: Option<&str>,
        timeout_ms: u64,
    ) -> Result<DeviceLease, PoolError> {
        fs::create_dir_all(&self.lease_dir).map_err(|source| PoolError::Io {
            path: self.lease_dir.clone(),
            source,
        })?;

        if candidates.is_empty() {
            return Err(PoolError::Exhausted {
                platform,
                candidates: Vec::new(),
                waited_ms: 0,
            });
        }

        let label = worker_label
            .map(str::to_owned)
            .or_else(|| std::env::var("PYTEST_XDIST_WORKER").ok())
            .or_else(|| std::env::var("VITEST_POOL_ID").ok())
            .unwrap_or_else(|| format!("pid-{}", std::process::id()));

        let started = Instant::now();
        let deadline = Duration::from_millis(timeout_ms);

        loop {
            for (slot_idx, candidate) in candidates.iter().enumerate() {
                if let Some(lease) =
                    self.try_claim_single(platform, candidate, slot_idx, &label)?
                {
                    return Ok(lease);
                }
            }

            if started.elapsed() >= deadline {
                return Err(PoolError::Exhausted {
                    platform,
                    candidates: candidates.to_vec(),
                    waited_ms: started.elapsed().as_millis() as u64,
                });
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    fn try_claim_single(
        &self,
        platform: PlatformKind,
        device_id: &str,
        slot_idx: usize,
        worker_label: &str,
    ) -> Result<Option<DeviceLease>, PoolError> {
        let key = format!("{platform:?}:{device_id}");
        {
            let mut mem = process_lease_table().lock();
            if mem.contains(&key) {
                return Ok(None);
            }
            mem.insert(key.clone());
        }

        let lock_path = self.lock_file_path(platform, device_id);
        match self.create_atomic_lockfile(&lock_path, platform, device_id, worker_label) {
            Ok(()) => Ok(Some(DeviceLease {
                inner: Arc::new(DeviceLeaseGuard {
                    key,
                    device_id: device_id.to_owned(),
                    platform,
                    slot_idx,
                    lock_path,
                }),
            })),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // Reclaim stale lockfile if the owning OS process crashed / no longer exists
                if self.reclaim_if_stale_pid(&lock_path)
                    && self
                        .create_atomic_lockfile(&lock_path, platform, device_id, worker_label)
                        .is_ok()
                {
                    return Ok(Some(DeviceLease {
                        inner: Arc::new(DeviceLeaseGuard {
                            key,
                            device_id: device_id.to_owned(),
                            platform,
                            slot_idx,
                            lock_path,
                        }),
                    }));
                }
                process_lease_table().lock().remove(&key);
                Ok(None)
            }
            Err(source) => {
                process_lease_table().lock().remove(&key);
                Err(PoolError::Io {
                    path: lock_path,
                    source,
                })
            }
        }
    }

    fn create_atomic_lockfile(
        &self,
        lock_path: &Path,
        platform: PlatformKind,
        device_id: &str,
        worker_label: &str,
    ) -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock_path)?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let rec = LeaseFileRecord {
            pid: std::process::id(),
            device_id: device_id.to_owned(),
            platform,
            worker_label: worker_label.to_owned(),
            acquired_unix_ms: now_ms,
        };
        let bytes = serde_json::to_vec(&rec).unwrap_or_default();
        f.write_all(&bytes)?;
        f.flush()?;
        Ok(())
    }

    fn reclaim_if_stale_pid(&self, lock_path: &Path) -> bool {
        let Ok(raw) = fs::read(lock_path) else {
            return false;
        };
        let Ok(rec) = serde_json::from_slice::<LeaseFileRecord>(&raw) else {
            return false;
        };
        if rec.pid == std::process::id() {
            return false;
        }
        if !is_pid_alive(rec.pid) {
            let _ = fs::remove_file(lock_path);
            return true;
        }
        false
    }

    fn lock_file_path(&self, platform: PlatformKind, device_id: &str) -> PathBuf {
        let clean: String = device_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        self.lease_dir.join(format!("{platform:?}_{clean}.lock"))
    }
}

fn is_pid_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .is_ok_and(|out| {
                if !out.status.success() {
                    return false;
                }
                let expected = format!("\"{pid}\"");
                String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .any(|line| line.split(',').nth(1).is_some_and(|col| col.trim() == expected))
            })
    }
    #[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .is_ok_and(|st| st.success())
    }
}

/// RAII device lease that automatically releases both the in-process slot and filesystem lock on drop.
#[derive(Clone, Debug)]
pub struct DeviceLease {
    inner: Arc<DeviceLeaseGuard>,
}

#[derive(Debug)]
struct DeviceLeaseGuard {
    key: String,
    device_id: String,
    platform: PlatformKind,
    slot_idx: usize,
    lock_path: PathBuf,
}

/// Maximum byte length of a Linux abstract Unix socket name (`sun_path` 108 bytes minus leading `\0`).
const MAX_ABSTRACT_SOCKET_LEN: usize = 107;
const SOCKET_PREFIX: &str = "oxium_agent_";

fn fnv1a_64_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Returns a per-device isolated Android abstract socket name (`oxium_agent_<serial>`),
/// bounded to Linux's 107-byte abstract `sun_path` limit with a deterministic hash suffix
/// for overlong remote/mDNS serials.
pub fn android_abstract_socket_for_serial(serial: &str) -> String {
    let clean: String = serial
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let candidate = format!("{SOCKET_PREFIX}{clean}");
    if candidate.len() <= MAX_ABSTRACT_SOCKET_LEN {
        return candidate;
    }
    let suffix = fnv1a_64_hex(serial.as_bytes());
    let keep = MAX_ABSTRACT_SOCKET_LEN - SOCKET_PREFIX.len() - 1 - suffix.len();
    format!("{SOCKET_PREFIX}{}_{suffix}", &clean[..keep])
}

impl DeviceLease {
    pub fn device_id(&self) -> &str {
        &self.inner.device_id
    }

    pub fn platform(&self) -> PlatformKind {
        self.inner.platform
    }

    pub fn slot_index(&self) -> usize {
        self.inner.slot_idx
    }

    /// Returns a per-device isolated Android abstract socket name (`oxium_agent_<serial>`).
    pub fn android_abstract_socket(&self) -> String {
        android_abstract_socket_for_serial(&self.inner.device_id)
    }

    /// Returns a deterministic per-simulator XCTest TCP port (`27951 + slot`) so parallel simulators never collide.
    pub fn ios_xctest_port(&self) -> u16 {
        27951u16.saturating_add(self.inner.slot_idx as u16)
    }
}

impl Drop for DeviceLeaseGuard {
    fn drop(&mut self) {
        process_lease_table().lock().remove(&self.key);
        let _ = fs::remove_file(&self.lock_path);
    }
}

#[cfg(test)]
mod tests {
    use super::android_abstract_socket_for_serial;

    #[test]
    fn sanitizes_remote_device_streaming_serial() {
        assert_eq!(
            android_abstract_socket_for_serial("localhost:43123"),
            "oxium_agent_localhost_43123"
        );
        assert_eq!(
            android_abstract_socket_for_serial("emulator-5554"),
            "oxium_agent_emulator_5554"
        );
    }

    #[test]
    fn bounds_overlong_serial_to_linux_sun_path_limit() {
        let a = format!("remote-device-{}._adb-tls-connect._tcp", "a".repeat(120));
        let b = format!("remote-device-{}._adb-tls-connect._tcp", "b".repeat(120));
        let sock_a = android_abstract_socket_for_serial(&a);
        let sock_b = android_abstract_socket_for_serial(&b);
        assert_eq!(sock_a.len(), 107);
        assert_eq!(sock_b.len(), 107);
        assert_ne!(sock_a, sock_b);
        assert_eq!(sock_a, android_abstract_socket_for_serial(&a));
    }
}
