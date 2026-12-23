/// Returns a readable battery charge, or None when no battery is available.
#[tauri::command]
pub fn get_battery_percent() -> Option<u8> {
    #[cfg(windows)]
    {
        use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

        let mut status = SYSTEM_POWER_STATUS::default();
        if unsafe { GetSystemPowerStatus(&mut status) }.is_err()
            || status.BatteryFlag == 255
            || status.BatteryFlag & 128 != 0
            || status.BatteryLifePercent > 100
        {
            return None;
        }
        Some(status.BatteryLifePercent)
    }
    #[cfg(not(windows))]
    {
        None
    }
}
