use crate::util::to_wide_null;
use std::ffi::c_void;
use std::mem::{size_of, transmute};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{PCSTR, PCWSTR};

const ID_INITIALIZE: u32 = 0x0150_E828;
const ID_ENUM_GPUS: u32 = 0xE5AC_921F;
const ID_I2C_WRITE_EX: u32 = 0x283A_C65A;
const ID_I2C_READ_EX: u32 = 0x4D7B_0709;
const ID_GET_DYNAMIC_PSTATES: u32 = 0x60DE_D2ED;
const ID_GET_THERMAL_SETTINGS: u32 = 0x0E36_40A56;

#[repr(C)]
struct NvI2cInfoV3 {
    version: u32,
    display_mask: u32,
    is_ddc_port: u8,
    i2c_dev_address: u8,
    i2c_reg_address: *mut u8,
    reg_addr_size: u32,
    data: *mut u8,
    size: u32,
    i2c_speed: u32,
    i2c_speed_khz: u32,
    port_id: u8,
    is_port_id_set: u32,
}

#[repr(C)]
#[derive(Default)]
struct NvGpuThermalSettingsV2 {
    version: u32,
    count: u32,
    sensor0: [i32; 5], // controller, min, max, current, target
    sensor1: [i32; 5],
    sensor2: [i32; 5],
}

#[repr(C)]
#[derive(Default)]
struct NvDynamicPStatesV1 {
    version: u32,
    flags: u32,
    gpu_present: u32,
    gpu_value: u32,
    fb_present: u32,
    fb_value: u32,
    vid_present: u32,
    vid_value: u32,
    bus_present: u32,
    bus_value: u32,
    rest: [u32; 8],
}

type DQueryInterface = unsafe extern "C" fn(u32) -> *mut c_void;
type DInitialize = unsafe extern "C" fn() -> i32;
type DEnumGpus = unsafe extern "C" fn(*mut usize, *mut u32) -> i32;
type DI2cXfer = unsafe extern "C" fn(usize, *mut NvI2cInfoV3, *mut u32) -> i32;
type DGetThermalSettings = unsafe extern "C" fn(usize, i32, *mut NvGpuThermalSettingsV2) -> i32;
type DGetDynamicPStates = unsafe extern "C" fn(usize, *mut NvDynamicPStatesV1) -> i32;

/// Direct NVIDIA NvAPI I2C & telemetry interface via nvapi64.dll.
pub struct NvApiI2c {
    _module: Option<HMODULE>,
    gpu_handles: Vec<usize>,
    initialized: bool,
    last_error: Option<String>,
    f_init: Option<DInitialize>,
    f_enum_gpus: Option<DEnumGpus>,
    f_i2c_write: Option<DI2cXfer>,
    f_i2c_read: Option<DI2cXfer>,
    f_get_thermal: Option<DGetThermalSettings>,
    f_get_pstates: Option<DGetDynamicPStates>,
}

unsafe impl Send for NvApiI2c {}

impl Default for NvApiI2c {
    fn default() -> Self {
        Self::new()
    }
}

impl NvApiI2c {
    pub fn new() -> Self {
        Self {
            _module: None,
            gpu_handles: Vec::new(),
            initialized: false,
            last_error: None,
            f_init: None,
            f_enum_gpus: None,
            f_i2c_write: None,
            f_i2c_read: None,
            f_get_thermal: None,
            f_get_pstates: None,
        }
    }

    pub fn gpu_count(&self) -> usize {
        self.gpu_handles.len()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn initialize(&mut self) -> bool {
        if self.initialized {
            return !self.gpu_handles.is_empty();
        }

        let wide = to_wide_null("nvapi64.dll");
        let dll = match unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) } {
            Ok(m) if !m.is_invalid() => m,
            _ => return false,
        };
        self._module = Some(dll);

        let Some(qi_proc) = (unsafe { GetProcAddress(dll, PCSTR(c"nvapi_QueryInterface".as_ptr().cast())) }) else {
            return false;
        };
        let qi: DQueryInterface = unsafe { transmute(qi_proc) };

        let bind = |id: u32| -> *mut c_void { unsafe { qi(id) } };

        let p_init = bind(ID_INITIALIZE);
        let p_enum = bind(ID_ENUM_GPUS);
        let p_write = bind(ID_I2C_WRITE_EX);
        let p_read = bind(ID_I2C_READ_EX);
        let p_therm = bind(ID_GET_THERMAL_SETTINGS);
        let p_ps = bind(ID_GET_DYNAMIC_PSTATES);

        if p_init.is_null() || p_enum.is_null() || p_write.is_null() || p_read.is_null() {
            return false;
        }

        unsafe {
            self.f_init = Some(transmute::<*mut c_void, DInitialize>(p_init));
            self.f_enum_gpus = Some(transmute::<*mut c_void, DEnumGpus>(p_enum));
            self.f_i2c_write = Some(transmute::<*mut c_void, DI2cXfer>(p_write));
            self.f_i2c_read = Some(transmute::<*mut c_void, DI2cXfer>(p_read));
            self.f_get_thermal = if p_therm.is_null() {
                None
            } else {
                Some(transmute::<*mut c_void, DGetThermalSettings>(p_therm))
            };
            self.f_get_pstates = if p_ps.is_null() {
                None
            } else {
                Some(transmute::<*mut c_void, DGetDynamicPStates>(p_ps))
            };
        }

        let init = self.f_init.unwrap();
        let enum_gpus = self.f_enum_gpus.unwrap();
        if unsafe { init() } != 0 {
            return false;
        }

        let mut handles = [0usize; 64];
        let mut count = 0u32;
        if unsafe { enum_gpus(handles.as_mut_ptr(), &mut count) } != 0 {
            return false;
        }

        self.gpu_handles.clear();
        for &h in handles.iter().take((count as usize).min(64)) {
            self.gpu_handles.push(h);
        }
        self.initialized = true;
        !self.gpu_handles.is_empty()
    }

    fn make_info(addr: u8, reg_ptr: *mut u8, data_ptr: *mut u8) -> NvI2cInfoV3 {
        NvI2cInfoV3 {
            version: (size_of::<NvI2cInfoV3>() as u32) | (3 << 16),
            display_mask: 0,
            is_ddc_port: 0,
            i2c_dev_address: (addr & 0x7F) << 1,
            i2c_reg_address: reg_ptr,
            reg_addr_size: 1,
            data: data_ptr,
            size: 1,
            i2c_speed: 0xFFFF,
            i2c_speed_khz: 0,
            port_id: 1,
            is_port_id_set: 1,
        }
    }

    pub fn read_byte_data(&self, addr: u8, reg: u8, gpu_idx: usize) -> Option<u8> {
        let gpu = *self.gpu_handles.get(gpu_idx)?;
        let f_read = self.f_i2c_read?;
        let mut reg_b = reg;
        let mut data_b = 0u8;
        let mut info = Self::make_info(addr, &mut reg_b, &mut data_b);
        let mut unknown = 0u32;
        if unsafe { f_read(gpu, &mut info, &mut unknown) } == 0 {
            Some(data_b)
        } else {
            None
        }
    }

    pub fn write_byte_data(&mut self, addr: u8, reg: u8, value: u8, gpu_idx: usize) -> bool {
        let Some(&gpu) = self.gpu_handles.get(gpu_idx) else {
            self.last_error = Some(format!("NvAPI GPU index {gpu_idx} missing"));
            return false;
        };
        let Some(f_write) = self.f_i2c_write else {
            self.last_error = Some("NvAPI_I2CWriteEx unavailable".into());
            return false;
        };
        let mut reg_b = reg;
        let mut data_b = value;
        let mut info = Self::make_info(addr, &mut reg_b, &mut data_b);
        let mut unknown = 0u32;
        let st = unsafe { f_write(gpu, &mut info, &mut unknown) };
        if st == 0 {
            self.last_error = None;
            true
        } else {
            self.last_error = Some(format!(
                "NvAPI I2C write 0x{addr:02X}[0x{reg:02X}] failed (status {st})"
            ));
            false
        }
    }

    pub fn try_get_telemetry(&self, gpu_idx: usize) -> Option<(i32, i32)> {
        let &gpu = self.gpu_handles.get(gpu_idx)?;
        let mut temp_c = 0i32;
        let mut load_pct = 0i32;
        let mut got_any = false;

        if let Some(f_therm) = self.f_get_thermal {
            let mut thermal = NvGpuThermalSettingsV2 {
                version: (size_of::<NvGpuThermalSettingsV2>() as u32) | (2 << 16),
                ..Default::default()
            };
            if unsafe { f_therm(gpu, 15, &mut thermal) } == 0 && thermal.count > 0 {
                let count = thermal.count.min(3);
                let best = if thermal.sensor0[4] == 1 {
                    thermal.sensor0[3]
                } else if count > 1 && thermal.sensor1[4] == 1 {
                    thermal.sensor1[3]
                } else if count > 2 && thermal.sensor2[4] == 1 {
                    thermal.sensor2[3]
                } else {
                    thermal.sensor0[3]
                };
                temp_c = best.clamp(0, 130);
                got_any = true;
            }
        }

        if let Some(f_ps) = self.f_get_pstates {
            let mut pstates = NvDynamicPStatesV1 {
                version: (size_of::<NvDynamicPStatesV1>() as u32) | (1 << 16),
                ..Default::default()
            };
            if unsafe { f_ps(gpu, &mut pstates) } == 0 && pstates.gpu_present != 0 {
                load_pct = (pstates.gpu_value as i32).clamp(0, 100);
                got_any = true;
            }
        }

        if got_any {
            Some((temp_c, load_pct))
        } else {
            None
        }
    }
}
