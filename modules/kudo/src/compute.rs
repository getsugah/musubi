//! Calcul sur la carte graphique : OpenCL choisi selon la carte et la distribution,
//! vérifié par un vrai calcul ; état ROCm (HIP) des cartes AMD.

use crate::detect::{Component, Kind};
use musubi_sdk::prelude::*;
use std::time::Duration;

pub const RESULT: &str = "/var/cache/musubi/kudo-opencl.txt";
const RUSTICL_ENV: &str = "/etc/environment.d/90-musubi-rusticl.conf";

/// Version de cible graphique des cartes AMD vues par ROCm (100301 = gfx1031).
pub fn amd_targets() -> Vec<u32> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/sys/class/kfd/kfd/topology/nodes") else { return out };
    for e in rd.flatten() {
        let props = files::read(e.path().join("properties")).unwrap_or_default();
        if let Some(v) = props.lines().find_map(|l| l.strip_prefix("gfx_target_version ")?.trim().parse::<u32>().ok())
            && v != 0
            && !out.contains(&v)
        {
            out.push(v);
        }
    }
    out
}

/// 100301 → « gfx1031 », 90010 → « gfx90a ».
pub fn gfx_name(v: u32) -> String {
    format!("gfx{}{}{:x}", v / 10000, (v / 100) % 100, v % 100)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Rocm {
    Official,
    Workaround(&'static str),
    Unsupported,
}

/// Prise en charge par ROCm d'après la liste d'AMD (cartes grand public et professionnelles).
pub fn rocm_support(v: u32) -> Rocm {
    let (major, minor, step) = (v / 10000, (v / 100) % 100, v % 100);
    match (major, minor, step) {
        (12.., _, _) => Rocm::Official,
        (11, 0, 0..=2) | (11, 5, 1) => Rocm::Official,
        (11, _, _) => Rocm::Workaround("11.0.0"),
        (10, 3, 0) => Rocm::Official,
        (10, 3, _) => Rocm::Workaround("10.3.0"),
        (9, 0, 8) | (9, 0, 0xa) | (9, 4, _) | (9, 5, _) => Rocm::Official,
        _ => Rocm::Unsupported,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stack {
    Rocm,
    Mesa(&'static str),
    Intel,
    Nvidia,
}

impl Stack {
    pub fn label(self) -> &'static str {
        match self {
            Stack::Rocm => "pilote ROCm d'AMD",
            Stack::Mesa(_) => "pilote libre Mesa (rusticl)",
            Stack::Intel => "pilote d'Intel",
            Stack::Nvidia => "pilote NVIDIA",
        }
    }
}

/// Le bon pilote OpenCL pour la première carte graphique utile.
pub fn choose(gpus: &[Component], targets: &[u32], family: Family) -> Option<Stack> {
    let amd = gpus.iter().any(|g| g.vendor_id == "1002");
    if amd {
        // ROCm à partir des cartes GCN 5 (Vega) quand le noyau les expose ; sinon Mesa
        return Some(if targets.iter().any(|v| *v >= 90000) { Stack::Rocm } else { Stack::Mesa("radeonsi") });
    }
    if gpus.iter().any(|g| g.vendor_id == "10de") {
        return Some(Stack::Nvidia);
    }
    if gpus.iter().any(|g| g.vendor_id == "8086") {
        // Debian 13 n'a pas le pilote d'Intel : Mesa (rusticl) prend la carte en charge
        return Some(if family == Family::Fedora { Stack::Intel } else { Stack::Mesa("iris") });
    }
    None
}

pub fn packages(stack: Stack, family: Family) -> Vec<&'static str> {
    let fedora = family == Family::Fedora;
    let main = match stack {
        Stack::Rocm => if fedora { "rocm-opencl" } else { "rocm-opencl-icd" },
        Stack::Mesa(_) => if fedora { "mesa-libOpenCL" } else { "mesa-opencl-icd" },
        Stack::Intel => "intel-compute-runtime",
        Stack::Nvidia => return Vec::new(),
    };
    vec![main, "clinfo"]
}

pub fn graphics(all: &[Component]) -> Vec<Component> {
    all.iter().filter(|c| c.kind == Kind::Graphics).cloned().collect()
}

/// Installe le pilote OpenCL et vérifie par un calcul.
pub fn install(cx: &mut Ctx, stack: Stack) -> Result<String> {
    let pk = packages(stack, cx.family());
    if pk.is_empty() {
        bail!("Avec une carte NVIDIA, OpenCL est fourni par le pilote du constructeur : installez-le depuis Propositions.");
    }
    pkg::install(cx, &Packages::exact(pk.iter().map(|s| s.to_string()).collect()))?;
    if let Stack::Mesa(drv) = stack {
        files::write(cx, RUSTICL_ENV, &format!("# Géré par Musubi (Kudō) : OpenCL de Mesa pour cette carte\nRUSTICL_ENABLE={drv}\n"), 0o644)?;
    }
    cx.progress("Vérification par un calcul sur la carte…");
    let (ok, text) = verify();
    if ok {
        Ok(format!("Calcul sur la carte graphique activé : {text}."))
    } else if matches!(stack, Stack::Mesa(_)) {
        Ok(format!("Pilote installé. {text} : rouvrez votre session, puis vérifiez de nouveau."))
    } else {
        bail!("Pilote installé, mais {text}.")
    }
}

pub fn remove(cx: &mut Ctx, stack: Stack) -> Result<String> {
    let pk: Vec<String> = packages(stack, cx.family()).into_iter().filter(|p| *p != "clinfo").map(String::from).collect();
    if !pk.is_empty() {
        pkg::remove(cx, &Packages::exact(pk))?;
    }
    if std::path::Path::new(RUSTICL_ENV).exists() {
        files::remove(cx, RUSTICL_ENV)?;
    }
    let _ = std::fs::remove_file(RESULT);
    Ok("Calcul sur la carte graphique désactivé.".into())
}

/// Lance le test dans un processus à part (un pilote qui plante ne fait pas tomber le module).
pub fn verify() -> (bool, String) {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let env_mesa = files::read(RUSTICL_ENV).and_then(|t| t.lines().find_map(|l| l.strip_prefix("RUSTICL_ENABLE=").map(str::to_string)));
    let mut c = std::process::Command::new(&exe);
    c.arg("opencl-test");
    if let Some(d) = env_mesa {
        c.env("RUSTICL_ENABLE", d);
    }
    let out = run_with_timeout(c, Duration::from_secs(90));
    let line = out.lines().rev().find(|l| l.starts_with("OK ") || l.starts_with("ERR ")).unwrap_or("ERR aucune carte OpenCL trouvée").to_string();
    let ok = line.starts_with("OK ");
    let text = line.split_once(' ').map(|x| x.1).unwrap_or("").to_string();
    let _ = std::fs::create_dir_all("/var/cache/musubi");
    let _ = std::fs::write(RESULT, &line);
    (ok, text)
}

fn run_with_timeout(mut c: std::process::Command, limit: Duration) -> String {
    use std::io::Read;
    c.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    let Ok(mut child) = c.spawn() else { return String::new() };
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return "ERR le pilote ne répond pas".into();
            }
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    let mut s = String::new();
    if let Some(mut o) = child.stdout.take() {
        let _ = o.read_to_string(&mut s);
    }
    s
}

pub fn last_result() -> Option<(bool, String)> {
    let l = files::read(RESULT)?;
    let l = l.trim();
    Some((l.starts_with("OK "), l.split_once(' ').map(|x| x.1).unwrap_or("").to_string()))
}

/* ───────────── Test OpenCL (processus « opencl-test ») ───────────── */

mod ffi {
    use std::ffi::{c_char, c_void};
    pub type Ptr = *mut c_void;
    pub type GetPlatformIDs = unsafe extern "C" fn(u32, *mut Ptr, *mut u32) -> i32;
    pub type GetDeviceIDs = unsafe extern "C" fn(Ptr, u64, u32, *mut Ptr, *mut u32) -> i32;
    pub type GetDeviceInfo = unsafe extern "C" fn(Ptr, u32, usize, *mut c_void, *mut usize) -> i32;
    pub type CreateContext = unsafe extern "C" fn(*const isize, u32, *const Ptr, Ptr, Ptr, *mut i32) -> Ptr;
    pub type CreateCommandQueue = unsafe extern "C" fn(Ptr, Ptr, u64, *mut i32) -> Ptr;
    pub type CreateBuffer = unsafe extern "C" fn(Ptr, u64, usize, *mut c_void, *mut i32) -> Ptr;
    pub type CreateProgramWithSource = unsafe extern "C" fn(Ptr, u32, *const *const c_char, *const usize, *mut i32) -> Ptr;
    pub type BuildProgram = unsafe extern "C" fn(Ptr, u32, *const Ptr, *const c_char, Ptr, Ptr) -> i32;
    pub type CreateKernel = unsafe extern "C" fn(Ptr, *const c_char, *mut i32) -> Ptr;
    pub type SetKernelArg = unsafe extern "C" fn(Ptr, u32, usize, *const c_void) -> i32;
    pub type EnqueueNDRangeKernel = unsafe extern "C" fn(Ptr, Ptr, u32, *const usize, *const usize, *const usize, u32, *const Ptr, *mut Ptr) -> i32;
    pub type EnqueueReadBuffer = unsafe extern "C" fn(Ptr, Ptr, u32, usize, usize, *mut c_void, u32, *const Ptr, *mut Ptr) -> i32;
}

/// Additionne 4 millions de nombres sur chaque carte et vérifie le résultat.
/// Affiche « OK <carte> » ou « ERR <raison> ». La bibliothèque est chargée à la volée :
/// le module démarre même sans OpenCL installé.
pub fn opencl_test() {
    match unsafe { run_test() } {
        Ok(name) => println!("OK calcul correct sur {name} (4 millions d'additions vérifiées)"),
        Err(e) => println!("ERR {e}"),
    }
}

unsafe fn run_test() -> std::result::Result<String, String> {
    use ffi::*;
    use std::ffi::{c_void, CString};
    let lib = unsafe { libc::dlopen(c"libOpenCL.so.1".as_ptr(), libc::RTLD_NOW) };
    if lib.is_null() {
        return Err("bibliothèque OpenCL absente".into());
    }
    macro_rules! sym {
        ($name:literal, $t:ty) => {{
            let p = unsafe { libc::dlsym(lib, concat!($name, "\0").as_ptr().cast()) };
            if p.is_null() {
                return Err(format!("fonction {} absente", $name));
            }
            unsafe { std::mem::transmute::<*mut c_void, $t>(p) }
        }};
    }
    let get_platforms = sym!("clGetPlatformIDs", GetPlatformIDs);
    let get_devices = sym!("clGetDeviceIDs", GetDeviceIDs);
    let get_info = sym!("clGetDeviceInfo", GetDeviceInfo);
    let create_context = sym!("clCreateContext", CreateContext);
    let create_queue = sym!("clCreateCommandQueue", CreateCommandQueue);
    let create_buffer = sym!("clCreateBuffer", CreateBuffer);
    let create_program = sym!("clCreateProgramWithSource", CreateProgramWithSource);
    let build = sym!("clBuildProgram", BuildProgram);
    let create_kernel = sym!("clCreateKernel", CreateKernel);
    let set_arg = sym!("clSetKernelArg", SetKernelArg);
    let enqueue = sym!("clEnqueueNDRangeKernel", EnqueueNDRangeKernel);
    let read = sym!("clEnqueueReadBuffer", EnqueueReadBuffer);

    let mut platforms = [std::ptr::null_mut(); 8];
    let mut np = 0u32;
    if unsafe { get_platforms(8, platforms.as_mut_ptr(), &mut np) } != 0 || np == 0 {
        return Err("aucune carte OpenCL trouvée".into());
    }
    let mut device: Ptr = std::ptr::null_mut();
    for p in platforms.iter().take(np as usize) {
        let mut n = 0u32;
        if unsafe { get_devices(*p, 1 << 2, 1, &mut device, &mut n) } == 0 && n > 0 {
            break;
        }
        device = std::ptr::null_mut();
    }
    if device.is_null() {
        return Err("aucune carte graphique vue par OpenCL".into());
    }
    let mut name = [0u8; 256];
    unsafe { get_info(device, 0x102B, name.len(), name.as_mut_ptr().cast(), std::ptr::null_mut()) };
    let name = String::from_utf8_lossy(&name).trim_end_matches('\0').trim().to_string();

    let n: usize = 4 * 1024 * 1024;
    let a: Vec<f32> = (0..n).map(|i| i as f32).collect();
    let b: Vec<f32> = (0..n).map(|i| 2.0 * i as f32).collect();
    let mut c = vec![0f32; n];
    let mut e = 0i32;
    let ctx = unsafe { create_context(std::ptr::null(), 1, &device, std::ptr::null_mut(), std::ptr::null_mut(), &mut e) };
    if ctx.is_null() {
        return Err(format!("{name} : contexte impossible ({e})"));
    }
    let q = unsafe { create_queue(ctx, device, 0, &mut e) };
    let ba = unsafe { create_buffer(ctx, 4 | 32, n * 4, a.as_ptr() as *mut c_void, &mut e) };
    let bb = unsafe { create_buffer(ctx, 4 | 32, n * 4, b.as_ptr() as *mut c_void, &mut e) };
    let bc = unsafe { create_buffer(ctx, 2, n * 4, std::ptr::null_mut(), &mut e) };
    if q.is_null() || ba.is_null() || bb.is_null() || bc.is_null() {
        return Err(format!("{name} : mémoire de la carte inaccessible ({e})"));
    }
    let src = CString::new("__kernel void add(__global const float *a, __global const float *b, __global float *c) { size_t i = get_global_id(0); c[i] = a[i] + b[i]; }").unwrap();
    let srcp = src.as_ptr();
    let prog = unsafe { create_program(ctx, 1, &srcp, std::ptr::null(), &mut e) };
    if prog.is_null() || unsafe { build(prog, 1, &device, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut()) } != 0 {
        return Err(format!("{name} : le pilote ne sait pas compiler pour cette carte"));
    }
    let k = unsafe { create_kernel(prog, c"add".as_ptr(), &mut e) };
    if k.is_null() {
        return Err(format!("{name} : noyau introuvable"));
    }
    for (i, buf) in [ba, bb, bc].iter().enumerate() {
        unsafe { set_arg(k, i as u32, std::mem::size_of::<Ptr>(), (buf as *const Ptr).cast()) };
    }
    if unsafe { enqueue(q, k, 1, std::ptr::null(), &n, std::ptr::null(), 0, std::ptr::null(), std::ptr::null_mut()) } != 0 {
        return Err(format!("{name} : calcul refusé"));
    }
    if unsafe { read(q, bc, 1, 0, n * 4, c.as_mut_ptr().cast(), 0, std::ptr::null(), std::ptr::null_mut()) } != 0 {
        return Err(format!("{name} : lecture du résultat impossible"));
    }
    let bad = (0..n).filter(|&i| c[i] != 3.0 * i as f32).count();
    if bad > 0 {
        return Err(format!("{name} : {bad} résultats faux"));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(vendor: &str) -> Component {
        Component { kind: Kind::Graphics, vendor_id: vendor.into(), vendor: String::new(), name: "x".into(), driver: None }
    }

    #[test]
    fn rocm_levels_and_names() {
        assert_eq!(gfx_name(100301), "gfx1031");
        assert_eq!(gfx_name(90010), "gfx90a");
        assert_eq!(gfx_name(110001), "gfx1101");
        assert_eq!(rocm_support(110001), Rocm::Official, "RX 7800 XT");
        assert_eq!(rocm_support(100301), Rocm::Workaround("10.3.0"), "RX 6700 XT");
        assert_eq!(rocm_support(100300), Rocm::Official);
        assert_eq!(rocm_support(110003), Rocm::Workaround("11.0.0"), "Radeon 780M");
        assert_eq!(rocm_support(80003), Rocm::Unsupported, "Polaris");
        assert_eq!(rocm_support(100100), Rocm::Unsupported, "RDNA 1");
    }

    #[test]
    fn chooses_the_right_driver() {
        assert_eq!(choose(&[gpu("1002")], &[100301], Family::Debian), Some(Stack::Rocm));
        assert_eq!(choose(&[gpu("1002")], &[], Family::Debian), Some(Stack::Mesa("radeonsi")), "carte AMD ancienne");
        assert_eq!(choose(&[gpu("8086")], &[], Family::Debian), Some(Stack::Mesa("iris")));
        assert_eq!(choose(&[gpu("8086")], &[], Family::Fedora), Some(Stack::Intel));
        assert_eq!(choose(&[gpu("10de")], &[], Family::Fedora), Some(Stack::Nvidia));
        assert_eq!(packages(Stack::Rocm, Family::Debian), vec!["rocm-opencl-icd", "clinfo"]);
        assert_eq!(packages(Stack::Rocm, Family::Fedora), vec!["rocm-opencl", "clinfo"]);
        assert!(packages(Stack::Nvidia, Family::Debian).is_empty());
    }
}
