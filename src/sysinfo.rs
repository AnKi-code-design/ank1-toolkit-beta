//! The System page (port of SystemInfo.cs). One PowerShell CIM call gathers the raw data; the field mapping,
//! device filtering and VRAM/version lookups happen here, so the output matches what ui.html expects.

use crate::engine;
use crate::json::{self, Jx};
use crate::win;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

const PS: &str = r#"
$ErrorActionPreference='SilentlyContinue'
Add-Type -AssemblyName System.Windows.Forms | Out-Null
$os = Get-CimInstance Win32_OperatingSystem
$up = (Get-Date) - $os.LastBootUpTime
$o = [ordered]@{}
$o.cs = Get-CimInstance Win32_ComputerSystem | Select-Object Manufacturer,Model,TotalPhysicalMemory
$o.os = [pscustomobject]@{ Caption=$os.Caption; Arch=$os.OSArchitecture;
  Installed=$(if($os.InstallDate){$os.InstallDate.ToString('yyyy-MM-dd')}else{''});
  Uptime=("{0}d {1}h {2}m" -f $up.Days,$up.Hours,$up.Minutes) }
$o.cpu = Get-CimInstance Win32_Processor | Select-Object -First 1 Name,NumberOfCores,NumberOfLogicalProcessors,MaxClockSpeed,SocketDesignation,L3CacheSize
$o.bb = Get-CimInstance Win32_BaseBoard | Select-Object Manufacturer,Product
$o.bios = Get-CimInstance Win32_BIOS | Select-Object SMBIOSBIOSVersion,@{n='ReleaseDate';e={$(if($_.ReleaseDate){$_.ReleaseDate.ToString('yyyy-MM-dd')}else{''})}}
$o.mem = @(Get-CimInstance Win32_PhysicalMemory | Select-Object DeviceLocator,Capacity,ConfiguredClockSpeed,Manufacturer,PartNumber)
$o.gpu = @(Get-CimInstance Win32_VideoController | Select-Object Name,DriverVersion,@{n='DriverDate';e={$(if($_.DriverDate){$_.DriverDate.ToString('yyyy-MM-dd')}else{''})}},CurrentHorizontalResolution,CurrentVerticalResolution,CurrentRefreshRate,PNPDeviceID)
$o.disks = @(Get-CimInstance MSFT_PhysicalDisk -Namespace root/Microsoft/Windows/Storage | Select-Object FriendlyName,Size,MediaType,BusType,HealthStatus)
$o.vols = @(Get-CimInstance MSFT_Volume -Namespace root/Microsoft/Windows/Storage | Select-Object @{n='DriveLetter';e={[string]$_.DriveLetter}},FileSystemLabel,Size,SizeRemaining,FileSystem)
$o.nics = @(Get-CimInstance MSFT_NetAdapter -Namespace root/StandardCimv2 | Select-Object Name,InterfaceDescription,MediaConnectState,State,Speed,ConnectorPresent,Virtual)
$o.monitors = @(Get-CimInstance WmiMonitorID -Namespace root/wmi | Select-Object @{n='Name';e={-join ($_.UserFriendlyName | Where-Object {$_ -ne 0} | ForEach-Object {[char]$_})}},@{n='Maker';e={-join ($_.ManufacturerName | Where-Object {$_ -ne 0} | ForEach-Object {[char]$_})}})
$o.screens = @([System.Windows.Forms.Screen]::AllScreens | ForEach-Object { [pscustomobject]@{w=$_.Bounds.Width; h=$_.Bounds.Height; primary=[bool]$_.Primary} })
$o.devices = @(Get-CimInstance Win32_PnPEntity | Where-Object {$_.Status -eq 'OK' -and $_.Present -ne $false} | Select-Object Name,PNPClass)
$o | ConvertTo-Json -Depth 6 -Compress
"#;

const NOISE: [&str; 21] = [
    "hid-compliant", "usb input device", "usb root hub", "generic usb hub", "usb composite device", "host controller",
    "hid keyboard device", "hid-compliant mouse", "virtual", "wan miniport", "microsoft kernel", "system controller",
    "vendor-defined", "consumer control", "root hub", "usb mass storage device", "bluetooth device (rfcomm",
    "bluetooth device (personal area", "microsoft bluetooth", "enumerator", "le enumerator",
];
const HID_KEEP: [&str; 15] = [
    "headset", "controller", "gamepad", "wheel", "audio", "webcam", "receiver", "dongle", "xbox", "dualsense",
    "logitech", "razer", "steelseries", "corsair", "hyperx",
];
const NET_KEEP: [&str; 6] = ["bluetooth", "wi-fi", "wifi", "wireless", "ethernet", "realtek", ];
const NET_KEEP2: [&str; 1] = ["intel"];
const DEV_CLASSES: [&str; 14] = [
    "Keyboard", "Mouse", "AudioEndpoint", "Camera", "Image", "Bluetooth", "Printer", "WPD", "DiskDrive", "Monitor",
    "Net", "MEDIA", "HIDClass", "USB",
];

fn num(v: &Value) -> Value {
    if v.is_number() {
        v.clone()
    } else {
        Value::Null
    }
}
fn s(v: &Value, k: &str) -> String {
    v.s(k).trim().to_string()
}

fn speed(bits: &Value) -> String {
    let b = json::to_long(bits) as f64;
    if b >= 1e9 {
        format!("{} Gbps", trim0(b / 1e9))
    } else if b >= 1e6 {
        format!("{:.0} Mbps", b / 1e6)
    } else if b > 0.0 {
        format!("{:.0} Kbps", b / 1e3)
    } else {
        "0 bps".into()
    }
}
fn trim0(x: f64) -> String {
    let s = format!("{x:.1}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub fn read() -> Value {
    let (_, o, _) = win::ps3(PS);
    let raw = json::parse(&o);
    if !raw.is_object() {
        return json!({ "error": "Could not read system information." });
    }
    let mut info = Map::new();

    // ---- machine
    let cs = raw.g("cs");
    let os = raw.g("os");
    let cpu = raw.g("cpu");
    let bb = raw.g("bb");
    let bios = raw.g("bios");
    info.insert("host".into(), json!(std::env::var("COMPUTERNAME").unwrap_or_default()));
    info.insert("maker".into(), json!(s(cs, "Manufacturer")));
    info.insert("model".into(), json!(s(cs, "Model")));
    info.insert("ram".into(), num(cs.g("TotalPhysicalMemory")));
    info.insert("os".into(), json!(s(os, "Caption")));
    let (_, _, dv) = win::reg_get("HKLM", r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "DisplayVersion");
    let (_, _, cb) = win::reg_get("HKLM", r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuild");
    let (_, _, ubr) = win::reg_get("HKLM", r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "UBR");
    info.insert("ver".into(), json!(json::to_s(&dv)));
    info.insert("build".into(), json!(format!("{}.{}", json::to_s(&cb), json::to_long(&ubr))));
    info.insert("arch".into(), json!(s(os, "Arch")));
    info.insert("installed".into(), json!(s(os, "Installed")));
    info.insert("uptime".into(), json!(s(os, "Uptime")));
    if cpu.is_object() {
        info.insert("cpu".into(), json!({
            "name": s(cpu, "Name"), "cores": num(cpu.g("NumberOfCores")), "threads": num(cpu.g("NumberOfLogicalProcessors")),
            "mhz": num(cpu.g("MaxClockSpeed")), "socket": s(cpu, "SocketDesignation"), "l3": num(cpu.g("L3CacheSize")),
        }));
    }
    info.insert("board".into(), json!({
        "maker": s(bb, "Manufacturer"), "product": s(bb, "Product"),
        "bios": s(bios, "SMBIOSBIOSVersion"), "biosdate": s(bios, "ReleaseDate"),
    }));
    info.insert("mem".into(), Value::from(json::arr(raw.g("mem")).iter().map(|m| json!({
        "slot": s(m, "DeviceLocator"), "size": num(m.g("Capacity")), "mhz": num(m.g("ConfiguredClockSpeed")),
        "maker": s(m, "Manufacturer"), "part": s(m, "PartNumber"),
    })).collect::<Vec<_>>()));

    // VRAM from the driver key (WMI caps it at 4 GB)
    let mut vram: HashMap<String, Value> = HashMap::new();
    for sub in win::reg_subkeys("HKLM", engine::GPU_CLASS).into_iter().filter(|s| s.chars().all(|c| c.is_ascii_digit())) {
        let key = format!("{}\\{sub}", engine::GPU_CLASS);
        let (e1, _, desc) = win::reg_get("HKLM", &key, "DriverDesc");
        let (e2, _, mem) = win::reg_get("HKLM", &key, "HardwareInformation.qwMemorySize");
        if e1 && e2 && mem.is_number() {
            vram.insert(json::to_s(&desc), mem);
        }
    }
    info.insert("gpu".into(), Value::from(json::arr(raw.g("gpu")).iter().map(|g| {
        let name = s(g, "Name");
        let pnp = s(g, "PNPDeviceID").to_uppercase();
        let mut d = json!({
            "name": name, "driver": s(g, "DriverVersion"), "date": s(g, "DriverDate"),
            "w": num(g.g("CurrentHorizontalResolution")), "h": num(g.g("CurrentVerticalResolution")),
            "hz": num(g.g("CurrentRefreshRate")), "pnp": s(g, "PNPDeviceID"),
            "vram": vram.get(&name).cloned().unwrap_or(Value::Null),
        });
        if name.to_uppercase().contains("BASIC DISPLAY") {
            let vendor = if pnp.contains("VEN_1002") { "AMD Radeon" } else if pnp.contains("VEN_8086") { "Intel" } else if pnp.contains("VEN_10DE") { "NVIDIA" } else { "" };
            d["name"] = json!(if vendor.is_empty() { "Unknown graphics adapter".into() } else { format!("{vendor} integrated graphics") });
            d["note"] = json!("no driver installed (Microsoft Basic Display Adapter)");
        }
        d
    }).collect::<Vec<_>>()));

    // ---- storage
    info.insert("disks".into(), Value::from(json::arr(raw.g("disks")).iter().map(|d| json!({
        "name": s(d, "FriendlyName"), "size": num(d.g("Size")),
        "media": match json::to_long(d.g("MediaType")) { 3 => "HDD", 4 => "SSD", 5 => "SCM", _ => "Unspecified" },
        "bus": match json::to_long(d.g("BusType")) { 1 => "SCSI", 3 => "ATA", 6 => "Fibre Channel", 7 => "USB", 8 => "RAID", 10 => "SAS", 11 => "SATA", 12 => "SD", 13 => "MMC", 15 => "File Backed Virtual", 16 => "Storage Spaces", 17 => "NVMe", _ => "Unknown" },
        "health": match json::to_long(d.g("HealthStatus")) { 0 => "Healthy", 1 => "Warning", 2 => "Unhealthy", _ => "Unknown" },
    })).collect::<Vec<_>>()));
    let mut vols: Vec<Value> = json::arr(raw.g("vols")).into_iter()
        .filter(|v| { let l = s(v, "DriveLetter"); !l.is_empty() && l != "\0" && json::to_long(v.g("Size")) > 0 })
        .map(|v| json!({ "l": s(&v, "DriveLetter"), "label": s(&v, "FileSystemLabel"), "size": num(v.g("Size")), "free": num(v.g("SizeRemaining")), "fs": s(&v, "FileSystem") }))
        .collect();
    vols.sort_by(|a, b| a.s("l").cmp(&b.s("l")));
    info.insert("vols".into(), Value::from(vols));

    // ---- network
    info.insert("nics".into(), Value::from(json::arr(raw.g("nics")).iter()
        .filter(|n| matches!(n.g("ConnectorPresent"), Value::Bool(true)) && !matches!(n.g("Virtual"), Value::Bool(true)))
        .filter(|n| !s(n, "InterfaceDescription").to_lowercase().contains("loopback"))
        .map(|n| json!({
            "name": s(n, "Name"), "desc": s(n, "InterfaceDescription"),
            "status": if json::to_long(n.g("State")) == 3 { "Disabled" } else if json::to_long(n.g("MediaConnectState")) == 1 { "Up" } else { "Disconnected" },
            "speed": speed(n.g("Speed")),
        })).collect::<Vec<_>>()));

    // ---- monitors / screens
    info.insert("monitors".into(), Value::from(json::arr(raw.g("monitors")).iter()
        .map(|m| json!({ "name": s(m, "Name"), "maker": s(m, "Maker") })).collect::<Vec<_>>()));
    info.insert("screens".into(), raw.g("screens").clone());

    // ---- devices
    info.insert("devices".into(), devices(raw.g("devices")));

    if !info.contains_key("cpu") {
        return json!({ "error": "Could not read system information." });
    }
    Value::Object(info)
}

fn devices(raw: &Value) -> Value {
    let wanted: Vec<String> = DEV_CLASSES.iter().map(|s| s.to_lowercase()).collect();
    let mut devs: Vec<Value> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut counts: HashMap<String, i64> = HashMap::new();
    let net_keep: Vec<&str> = NET_KEEP.iter().chain(NET_KEEP2.iter()).copied().collect();

    for d in json::arr(raw) {
        let c = s(&d, "PNPClass");
        let n = s(&d, "Name");
        if c.is_empty() || !wanted.contains(&c.to_lowercase()) {
            continue;
        }
        let low = n.to_lowercase();
        if (c == "Keyboard" || c == "Mouse") && !n.is_empty() {
            let key = format!("{c}|{n}");
            let e = counts.entry(key.clone()).or_insert(0);
            *e += 1;
            if *e == 1 {
                devs.push(json!({ "c": c, "n": n }));
            }
            continue;
        }
        if n.is_empty() || NOISE.iter().any(|x| low.contains(x)) || seen.contains(&format!("{c}|{low}")) {
            continue;
        }
        if (c == "HIDClass" || c == "USB") && !HID_KEEP.iter().any(|x| low.contains(x)) {
            continue;
        }
        if c == "Net" && !net_keep.iter().any(|x| low.contains(x)) {
            continue;
        }
        seen.insert(format!("{c}|{low}"));
        devs.push(json!({ "c": c, "n": n }));
    }
    for d in devs.iter_mut() {
        let key = format!("{}|{}", d.s("c"), d.s("n"));
        if let Some(&x) = counts.get(&key) {
            if x > 1 {
                d["x"] = json!(x);
            }
        }
    }
    Value::from(devs)
}
