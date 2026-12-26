//! The public MaaCore C ABI (include/AsstCaller.h). Only a trusted local
//! installation selected by the agent is loaded, in a dedicated worker.
use super::events::Events;
use anyhow::{Context, Result, ensure};
use libloading::Library;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    ptr::NonNull,
    sync::Arc,
};

type Handle = *mut c_void;
type Text = *const c_char;
type Callback = unsafe extern "system" fn(i32, Text, *mut c_void);
type Flag = unsafe extern "system" fn(Handle) -> u8;
type PathOp = unsafe extern "system" fn(Text) -> u8;

pub(super) struct Api {
    version: unsafe extern "system" fn() -> Text,
    user_dir: PathOp,
    load: PathOp,
    create: unsafe extern "system" fn(Callback, *mut c_void) -> Handle,
    destroy: unsafe extern "system" fn(Handle),
    option: unsafe extern "system" fn(Handle, i32, Text) -> u8,
    connect: unsafe extern "system" fn(Handle, Text, Text, Text) -> u8,
    append: unsafe extern "system" fn(Handle, Text, Text) -> i32,
    image: unsafe extern "system" fn(Handle, *mut c_void, u64) -> u64,
    start: Flag,
    running: Flag,
    stop: Flag,
    _library: Library,
}

unsafe extern "system" fn callback(code: i32, details: Text, context: *mut c_void) {
    // SAFETY: create() passed this synchronized state to MaaCore.
    // AsstDestroy joins the callback thread before the Arc is dropped.
    let events = unsafe { &*context.cast::<Events>() };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let raw = if details.is_null() {
            &[][..]
        } else {
            // SAFETY: MaaCore supplies a C string valid through this call.
            unsafe { CStr::from_ptr(details) }.to_bytes()
        };
        events.receive(code, raw);
    }));
    if result.is_err() {
        events.abort();
    }
}

impl Api {
    pub fn open(root: &Path) -> Result<Self> {
        // SAFETY: the operator supplies a trusted MaaCore build. Signatures
        // match AsstCaller.h (AsstBool=u8, AsstSize=u64, AsstId=i32).
        // Keep the library alive through the final instance destruction.
        unsafe {
            #[cfg(not(windows))]
            let lib = Library::new(root.join("libMaaCore.so"))?;
            #[cfg(windows)]
            let lib = Library::from(libloading::os::windows::Library::load_with_flags(
                root.join("MaaCore.dll"),
                0x100 | 0x1000, // DLL_LOAD_DIR and DEFAULT_DIRS
            )?);
            Ok(Self {
                version: *lib.get(b"AsstGetVersion")?,
                user_dir: *lib.get(b"AsstSetUserDir")?,
                load: *lib.get(b"AsstLoadResource")?,
                create: *lib.get(b"AsstCreateEx")?,
                destroy: *lib.get(b"AsstDestroy")?,
                option: *lib.get(b"AsstSetInstanceOption")?,
                connect: *lib.get(b"AsstConnect")?,
                append: *lib.get(b"AsstAppendTask")?,
                image: *lib.get(b"AsstGetImageBgr")?,
                start: *lib.get(b"AsstStart")?,
                running: *lib.get(b"AsstRunning")?,
                stop: *lib.get(b"AsstStop")?,
                _library: lib,
            })
        }
    }

    pub fn version(&self) -> Result<&str> {
        // SAFETY: AsstGetVersion returns a library-owned, static C string.
        let ptr = unsafe { (self.version)() };
        ensure!(!ptr.is_null(), "MaaCore version unavailable");
        Ok(unsafe { CStr::from_ptr(ptr) }.to_str()?)
    }

    fn path(&self, op: PathOp, root: &Path, error: &str) -> Result<()> {
        let dir = CString::new(root.as_os_str().as_encoded_bytes())?;
        // SAFETY: the directory C string outlives the synchronous call.
        ensure!(unsafe { op(dir.as_ptr()) } != 0, "{error}");
        Ok(())
    }

    pub fn set_user_dir(&self, root: &Path) -> Result<()> {
        self.path(self.user_dir, root, "MaaCore user directory")
    }

    pub fn load(&self, root: &Path) -> Result<()> {
        self.path(self.load, root, "MaaCore resources")
    }

    pub fn create(&self, events: Events) -> Result<Instance<'_>> {
        let events = Arc::new(events);
        let user = Arc::as_ptr(&events).cast_mut().cast();
        // SAFETY: the Arc keeps the callback state alive through destroy.
        let raw = unsafe { (self.create)(callback, user) };
        let handle = NonNull::new(raw).context("MaaCore create")?;
        Ok(Instance {
            api: self,
            handle,
            events,
        })
    }
}

pub(super) struct Instance<'a> {
    api: &'a Api,
    handle: NonNull<c_void>,
    events: Arc<Events>,
}

impl Instance<'_> {
    pub fn events(&self) -> &Events {
        &self.events
    }

    pub fn connect(&self, mode: &str, adb: &str, address: &str, config: &str) -> Result<bool> {
        let [mode, adb, address, config] = [mode, adb, address, config].map(CString::new);
        let (mode, adb, address, config) = (mode?, adb?, address?, config?);
        let handle = self.handle.as_ptr();
        // SAFETY: the handle and strings remain valid for both calls.
        unsafe {
            ensure!(
                (self.api.option)(handle, 2, mode.as_ptr()) != 0,
                "MaaCore touch mode unavailable"
            );
            Ok((self.api.connect)(handle, adb.as_ptr(), address.as_ptr(), config.as_ptr()) != 0)
        }
    }

    pub fn verify_frame(&self) -> Result<()> {
        let mut frame = vec![0u8; 1280 * 720 * 3];
        let size = frame.len() as u64;
        // SAFETY: AsstGetImageBgr is passed the exact buffer capacity in bytes.
        let copied =
            unsafe { (self.api.image)(self.handle.as_ptr(), frame.as_mut_ptr().cast(), size) };
        ensure!(copied == size, "MaaCore window capture failed");
        Ok(())
    }

    pub fn start(&self, task: &str, params: &str) -> Result<()> {
        let task = CString::new(task)?;
        let params = CString::new(params)?;
        let handle = self.handle.as_ptr();
        // SAFETY: MaaCore copies task data during append. This instance owns the handle.
        unsafe {
            ensure!(
                (self.api.append)(handle, task.as_ptr(), params.as_ptr()) != 0,
                "MaaCore rejected task"
            );
            ensure!((self.api.start)(handle) != 0, "MaaCore start");
        }
        Ok(())
    }

    pub fn running(&self) -> bool {
        // SAFETY: only Drop destroys our handle, after all method calls.
        unsafe { (self.api.running)(self.handle.as_ptr()) != 0 }
    }
}

impl Drop for Instance<'_> {
    fn drop(&mut self) {
        // SAFETY: the API, callback and context outlive this call.
        unsafe {
            if self.running() {
                (self.api.stop)(self.handle.as_ptr());
            }
            (self.api.destroy)(self.handle.as_ptr());
        }
    }
}
