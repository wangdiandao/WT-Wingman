use serde::{Deserialize, Serialize};

/// Executable names belonging to running War Thunder game clients.
pub const WT_PROCESS_NAMES: &[&str] = &[
    "aces.exe",
    "aces-min-cpu.exe",
    "aces-be.exe",
    "aces_be.exe",
    #[cfg(not(windows))]
    "aces",
    #[cfg(not(windows))]
    "aces-min-cpu",
];

/// Descriptor of a detected running process.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RunningProcess {
    /// OS process identifier.
    pub pid: u32,
    /// Executable filename (for example `"aces.exe"`).
    pub name: String,
}

/// Trait abstracting process detection so higher crates can be tested headlessly with mocks.
pub trait ProcessChecker: Send + Sync {
    /// Returns all currently running processes whose executable name matches any entry in `names`
    /// (case-insensitively).
    fn running_processes_matching(&self, names: &[&str]) -> Vec<RunningProcess>;

    /// Returns `true` if any process matching `names` is currently running.
    fn is_any_running(&self, names: &[&str]) -> bool {
        !self.running_processes_matching(names).is_empty()
    }

    /// Returns all currently running War Thunder client processes.
    fn running_war_thunder_processes(&self) -> Vec<RunningProcess> {
        self.running_processes_matching(WT_PROCESS_NAMES)
    }

    /// Returns `true` if any War Thunder client executable is running.
    fn is_war_thunder_running(&self) -> bool {
        self.is_any_running(WT_PROCESS_NAMES)
    }
}

impl<T: ProcessChecker + ?Sized> ProcessChecker for std::sync::Arc<T> {
    fn running_processes_matching(&self, names: &[&str]) -> Vec<RunningProcess> {
        (**self).running_processes_matching(names)
    }

    fn is_any_running(&self, names: &[&str]) -> bool {
        (**self).is_any_running(names)
    }

    fn running_war_thunder_processes(&self) -> Vec<RunningProcess> {
        (**self).running_war_thunder_processes()
    }

    fn is_war_thunder_running(&self) -> bool {
        (**self).is_war_thunder_running()
    }
}

impl<T: ProcessChecker + ?Sized> ProcessChecker for Box<T> {
    fn running_processes_matching(&self, names: &[&str]) -> Vec<RunningProcess> {
        (**self).running_processes_matching(names)
    }

    fn is_any_running(&self, names: &[&str]) -> bool {
        (**self).is_any_running(names)
    }

    fn running_war_thunder_processes(&self) -> Vec<RunningProcess> {
        (**self).running_war_thunder_processes()
    }

    fn is_war_thunder_running(&self) -> bool {
        (**self).is_war_thunder_running()
    }
}

/// Production [`ProcessChecker`] backed by native OS APIs.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemProcessChecker;

impl ProcessChecker for SystemProcessChecker {
    fn running_processes_matching(&self, names: &[&str]) -> Vec<RunningProcess> {
        if names.is_empty() {
            return Vec::new();
        }
        platform_running_processes_matching(names)
    }
}

/// Deterministic mock [`ProcessChecker`] for headless unit and integration tests.
#[derive(Debug, Clone, Default)]
pub struct MockProcessChecker {
    processes: Vec<RunningProcess>,
}

impl MockProcessChecker {
    /// Creates a mock reporting no running processes.
    #[must_use]
    pub fn idle() -> Self {
        Self {
            processes: Vec::new(),
        }
    }

    /// Creates a mock reporting the given executable names as running.
    #[must_use]
    pub fn with_names<I, S>(names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let processes = names
            .into_iter()
            .enumerate()
            .map(|(idx, name)| RunningProcess {
                pid: 1000 + idx as u32,
                name: name.into(),
            })
            .collect();
        Self { processes }
    }

    /// Creates a mock reporting explicit [`RunningProcess`] entries.
    #[must_use]
    pub fn with_processes(processes: Vec<RunningProcess>) -> Self {
        Self { processes }
    }
}

impl ProcessChecker for MockProcessChecker {
    fn running_processes_matching(&self, names: &[&str]) -> Vec<RunningProcess> {
        self.processes
            .iter()
            .filter(|proc| {
                names
                    .iter()
                    .any(|target| proc.name.eq_ignore_ascii_case(target))
            })
            .cloned()
            .collect()
    }
}

/// Returns `true` if any War Thunder game process (`aces.exe`, `aces-min-cpu.exe`, `aces-be.exe`)
/// is currently running on this machine.
#[must_use]
pub fn is_war_thunder_running() -> bool {
    SystemProcessChecker.is_war_thunder_running()
}

/// Lists all currently running War Thunder game processes on this machine.
#[must_use]
pub fn running_war_thunder_processes() -> Vec<RunningProcess> {
    SystemProcessChecker.running_war_thunder_processes()
}

#[cfg(windows)]
fn platform_running_processes_matching(names: &[&str]) -> Vec<RunningProcess> {
    use std::ffi::OsString;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }

    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;

    let mut matches = Vec::new();
    let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) };
    while ok != 0 {
        let nul_pos = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = OsString::from_wide(&entry.szExeFile[..nul_pos])
            .to_string_lossy()
            .into_owned();
        if names.iter().any(|target| name.eq_ignore_ascii_case(target)) {
            matches.push(RunningProcess {
                pid: entry.th32ProcessID,
                name,
            });
        }
        ok = unsafe { Process32NextW(snapshot, &mut entry) };
    }

    unsafe {
        CloseHandle(snapshot);
    }
    matches
}

#[cfg(not(windows))]
fn platform_running_processes_matching(names: &[&str]) -> Vec<RunningProcess> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::new());

    system
        .processes()
        .iter()
        .filter_map(|(pid, proc_info)| {
            let name = proc_info.name().to_string_lossy().into_owned();
            if names.iter().any(|target| name.eq_ignore_ascii_case(target)) {
                Some(RunningProcess {
                    pid: pid.as_u32(),
                    name,
                })
            } else {
                None
            }
        })
        .collect()
}
