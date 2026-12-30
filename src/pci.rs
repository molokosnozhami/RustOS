use crate::{inl, outl, Serial};

const CONFIG_ADDRESS: u16 = 0xcf8;
const CONFIG_DATA: u16 = 0xcfc;

#[derive(Clone, Copy)]
pub struct Device {
    pub bus: u8,
    pub slot: u8,
    pub function: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
}

impl Device {
    #[cfg(not(loader))]
    pub fn write32(&self, offset: u8, value: u32) {
        config_write32(self.bus, self.slot, self.function, offset, value);
    }

    // Called only during device discovery, before taking ownership of DMA.
    #[cfg(not(loader))]
    pub fn usb_bar(&self) -> crate::fs::Result<(usize, usize)> {
        let lo = self.read32(0x10);
        if !matches!(lo & 7, 0 | 4) || (lo & 4 != 0 && self.read32(0x14) != 0) {
            return Err("unsupported USB BAR");
        }
        let base = (lo & !15) as usize;
        let cmd = self.read32(4) & 0xffff;
        self.write32(4, cmd & !7);
        self.write32(0x10, u32::MAX);
        let size = (self.read32(0x10) & !15).wrapping_neg() as usize;
        self.write32(0x10, lo);
        self.write32(4, cmd);
        if !size.is_power_of_two() || size > 1 << 20 || !base.is_multiple_of(size) {
            return Err("invalid USB BAR size");
        }
        crate::memory::paging::map_device(base & !4095, size + (base & 4095))?;
        self.enable_memory_and_bus_mastering();
        Ok((base, size))
    }

    pub fn read32(&self, offset: u8) -> u32 {
        config_read32(self.bus, self.slot, self.function, offset)
    }

    pub fn enable_memory_and_bus_mastering(&self) {
        let command = self.read32(0x04);
        config_write32(
            self.bus,
            self.slot,
            self.function,
            0x04,
            command | 0x0000_0006,
        );
    }
}

pub fn find_storage_controller(serial: &Serial) -> Option<Device> {
    let mut found = None;
    if find(|d| {
        if d.class == 1 && matches!(d.subclass, 1 | 6) {
            if found.is_some() {
                return true;
            }
            found = Some(*d);
        }
        false
    })
    .is_some()
    {
        serial.write_str("ATA/AHCI: multiple controllers, no automatic selection\r\n");
        return None;
    }
    let device = found?;
    serial.write_str("pci storage controller ");
    serial.write_hex_byte(device.class);
    serial.write_byte(b':');
    serial.write_hex_byte(device.subclass);
    serial.write_byte(b':');
    serial.write_hex_byte(device.prog_if);
    serial.write_str(" vendor=");
    serial.write_hex_byte((device.vendor_id >> 8) as u8);
    serial.write_hex_byte(device.vendor_id as u8);
    serial.write_str(" device=");
    serial.write_hex_byte((device.device_id >> 8) as u8);
    serial.write_hex_byte(device.device_id as u8);
    serial.write_str("\r\n");
    Some(device)
}

pub fn find(mut matches: impl FnMut(&Device) -> bool) -> Option<Device> {
    let mut bus = 0u16;
    while bus < 256 {
        let mut slot = 0u8;
        while slot < 32 {
            let header = config_read32(bus as u8, slot, 0, 0x0c);
            if header == u32::MAX {
                slot += 1;
                continue;
            }
            let multifunction = (header >> 16) & 0x80 != 0;
            let function_count = if multifunction { 8 } else { 1 };

            let mut function = 0u8;
            while function < function_count {
                if let Some(device) = read_device(bus as u8, slot, function) {
                    if matches(&device) {
                        return Some(device);
                    }
                }
                function += 1;
            }
            slot += 1;
        }
        bus += 1;
    }
    None
}

impl Device {
    #[allow(dead_code)] // stage two shares PCI enumeration, not Ethernet
    pub fn ethernet_bar(&self) -> Option<usize> {
        let bar = self.read32(0x10);
        if bar & 15 != 0 || bar == 0 {
            return None;
        }
        let cmd = self.read32(4) & 0xffff;
        let set = |off, val| config_write32(self.bus, self.slot, self.function, off, val);
        set(4, cmd & !7);
        set(0x10, u32::MAX);
        let mask = self.read32(0x10);
        set(0x10, bar);
        set(4, cmd);
        (mask == 0xfffe0000).then_some(bar as usize)
    }
}
fn read_device(bus: u8, slot: u8, function: u8) -> Option<Device> {
    let id = config_read32(bus, slot, function, 0x00);
    let vendor_id = id as u16;
    if vendor_id == 0xffff {
        return None;
    }

    let class_info = config_read32(bus, slot, function, 0x08);
    Some(Device {
        bus,
        slot,
        function,
        vendor_id,
        device_id: (id >> 16) as u16,
        class: (class_info >> 24) as u8,
        subclass: (class_info >> 16) as u8,
        prog_if: (class_info >> 8) as u8,
    })
}

fn config_read32(bus: u8, slot: u8, function: u8, offset: u8) -> u32 {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((function as u32) << 8)
        | ((offset as u32) & 0xfc);
    unsafe {
        outl(CONFIG_ADDRESS, address);
        inl(CONFIG_DATA)
    }
}

fn config_write32(bus: u8, slot: u8, function: u8, offset: u8, value: u32) {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((function as u32) << 8)
        | ((offset as u32) & 0xfc);
    unsafe {
        outl(CONFIG_ADDRESS, address);
        outl(CONFIG_DATA, value);
    }
}
