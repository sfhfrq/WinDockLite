use windows::Win32::Foundation::FILETIME;
use windows::Win32::NetworkManagement::IpHelper::{
    GetIfTable, IF_OPER_STATUS_OPERATIONAL, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211,
    MIB_IFTABLE,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkKind {
    #[default]
    Offline,
    Wifi,
    Ethernet,
}

#[derive(Debug, Clone, Default)]
pub struct SystemMetrics {
    pub cpu_percent: u32,
    pub ram_used_mb: u64,
    pub ram_percent: u32,
    pub battery_percent: Option<u8>,
    pub battery_charging: bool,
    pub network: NetworkKind,
    pub time_str: String,
}

pub struct MetricsCollector {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    initialized: bool,
}

impl MetricsCollector {
    pub fn new() -> Self {
        Self {
            prev_idle: 0,
            prev_kernel: 0,
            prev_user: 0,
            initialized: false,
        }
    }

    pub fn collect(&mut self) -> SystemMetrics {
        let cpu_percent = self.sample_cpu();
        let (ram_used_mb, ram_percent) = sample_memory();
        let (battery_percent, battery_charging) = sample_battery();
        let network = sample_network();
        let time_str = sample_local_time();

        SystemMetrics {
            cpu_percent,
            ram_used_mb,
            ram_percent,
            battery_percent,
            battery_charging,
            network,
            time_str,
        }
    }

    fn sample_cpu(&mut self) -> u32 {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();

        if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
            return 0;
        }

        let idle_u64 = filetime_to_u64(idle);
        let kernel_u64 = filetime_to_u64(kernel);
        let user_u64 = filetime_to_u64(user);

        if !self.initialized {
            self.prev_idle = idle_u64;
            self.prev_kernel = kernel_u64;
            self.prev_user = user_u64;
            self.initialized = true;
            return 0;
        }

        let idle_diff = idle_u64.saturating_sub(self.prev_idle);
        let kernel_diff = kernel_u64.saturating_sub(self.prev_kernel);
        let user_diff = user_u64.saturating_sub(self.prev_user);

        self.prev_idle = idle_u64;
        self.prev_kernel = kernel_u64;
        self.prev_user = user_u64;

        let total = kernel_diff.saturating_add(user_diff);
        if total == 0 {
            return 0;
        }

        let busy = total.saturating_sub(idle_diff);
        ((busy * 100) / total).min(100) as u32
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn sample_memory() -> (u64, u32) {
    let mut mem = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };

    if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_err() {
        return (0, 0);
    }

    let total_mb = mem.ullTotalPhys / (1024 * 1024);
    let avail_mb = mem.ullAvailPhys / (1024 * 1024);
    let used_mb = total_mb.saturating_sub(avail_mb);
    (used_mb, mem.dwMemoryLoad)
}

fn sample_battery() -> (Option<u8>, bool) {
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        return (None, false);
    }

    let percent = if status.BatteryLifePercent <= 100 {
        Some(status.BatteryLifePercent)
    } else {
        None
    };
    let charging = status.ACLineStatus == 1;
    (percent, charging)
}

/// Inspects active IP network interfaces directly via `GetIfTable` without
/// starting or modifying any Windows Services.
fn sample_network() -> NetworkKind {
    let mut size: u32 = 0;
    unsafe {
        let _ = GetIfTable(None, &mut size, false);
        if size == 0 {
            return NetworkKind::Offline;
        }
        let mut buf = vec![0u8; size as usize];
        let table = buf.as_mut_ptr() as *mut MIB_IFTABLE;
        if GetIfTable(Some(table), &mut size, false) != 0 {
            return NetworkKind::Offline;
        }
        let count = (*table).dwNumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).table.as_ptr(), count);

        let mut has_eth = false;
        for row in rows {
            if row.dwOperStatus == IF_OPER_STATUS_OPERATIONAL && row.dwInOctets > 0 {
                if row.dwType == IF_TYPE_IEEE80211 {
                    return NetworkKind::Wifi;
                }
                if row.dwType == IF_TYPE_ETHERNET_CSMACD {
                    has_eth = true;
                }
            }
        }
        if has_eth {
            NetworkKind::Ethernet
        } else {
            NetworkKind::Offline
        }
    }
}

fn sample_local_time() -> String {
    let st = unsafe { GetLocalTime() };
    let weekday = match st.wDayOfWeek {
        0 => "Sun",
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        _ => "Sat",
    };
    format!(
        "{} {:02}/{:02} {:02}:{:02}",
        weekday, st.wDay, st.wMonth, st.wHour, st.wMinute
    )
}
