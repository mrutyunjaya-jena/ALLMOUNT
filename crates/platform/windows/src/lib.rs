//! Windows WinFsp virtual drive mounting adapter for ALLMOUNT.

#[cfg(windows)]
mod winfsp_fs {
    use allmount_core::{AllmountError, DriveId, NodeKind, Result, VfsNode};
    use allmount_virtual_filesystem::VirtualFileSystem;
    use chrono::{DateTime, Utc};
    use std::ffi::c_void;
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use tokio::runtime::Handle;
    use tracing::{debug, info, warn};
    use uuid::Uuid;
    use windows::core::{w, HSTRING};
    use windows::Win32::Foundation::{
        STATUS_DIRECTORY_NOT_EMPTY, STATUS_INVALID_PARAMETER, STATUS_NOT_A_DIRECTORY,
        STATUS_OBJECT_NAME_COLLISION, STATUS_OBJECT_NAME_NOT_FOUND, STATUS_UNEXPECTED_IO_ERROR,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    };

    const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
    const FILE_NON_DIRECTORY_FILE: u32 = 0x0000_0040;
    use windows::Win32::System::LibraryLoader::LoadLibraryW;
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
    };
    use winfsp::filesystem::{
        DirBuffer, DirInfo, DirMarker, FileInfo, FileSecurity, FileSystemContext, OpenFileInfo,
        VolumeInfo, WideNameInfo,
    };
    use winfsp::host::{FileSystemHost, VolumeParams};
    use winfsp::U16CStr;

    static WINFSP_INIT: OnceLock<std::result::Result<(), String>> = OnceLock::new();

    /// Ensures the WinFsp runtime DLL (`winfsp-x64.dll` etc.) is loaded from the system WinFsp
    /// installation if it is not already in the executable directory or PATH, then initializes WinFsp.
    pub fn ensure_winfsp_initialized() -> Result<()> {
        let res = WINFSP_INIT.get_or_init(|| {
            preload_system_winfsp_dll();
            winfsp::winfsp_init()
                .map(|_| ())
                .map_err(|e| format!("WinFsp runtime initialization failed ({e}). Please ensure WinFsp is installed from https://winfsp.dev/"))
        });
        match res {
            Ok(()) => Ok(()),
            Err(msg) => Err(AllmountError::Platform(msg.clone())),
        }
    }

    fn preload_system_winfsp_dll() {
        let dll_name = if cfg!(target_arch = "x86_64") {
            "winfsp-x64.dll"
        } else if cfg!(target_arch = "x86") {
            "winfsp-x86.dll"
        } else if cfg!(target_arch = "aarch64") {
            "winfsp-a64.dll"
        } else {
            return;
        };

        // Fast path: if already on PATH or alongside executable.
        if unsafe { LoadLibraryW(&HSTRING::from(dll_name)) }.is_ok() {
            return;
        }

        // Read InstallDir from HKLM\SOFTWARE\WOW6432Node\WinFsp or HKLM\SOFTWARE\WinFsp.
        for subkey in [w!("SOFTWARE\\WOW6432Node\\WinFsp"), w!("SOFTWARE\\WinFsp")] {
            let mut buf = [0u16; 512];
            let mut size = (buf.len() * 2) as u32;
            let status = unsafe {
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    subkey,
                    w!("InstallDir"),
                    RRF_RT_REG_SZ,
                    None,
                    Some(buf.as_mut_ptr().cast()),
                    Some(&mut size),
                )
            };
            if status.is_ok() {
                let len = (size as usize / 2).saturating_sub(1);
                let dir = String::from_utf16_lossy(&buf[..len]);
                let candidate = PathBuf::from(dir).join("bin").join(dll_name);
                if candidate.exists() {
                    let h = HSTRING::from(candidate.as_os_str());
                    if unsafe { LoadLibraryW(&h) }.is_ok() {
                        return;
                    }
                }
            }
        }
    }

    pub struct AllmountFileContext {
        vfs_path: String,
        is_dir: bool,
        dir_buffer: DirBuffer,
        staged_write_path: Option<PathBuf>,
        staged_file: Mutex<Option<std::fs::File>>,
        dirty: AtomicBool,
        delete_on_cleanup: AtomicBool,
    }

    pub struct AllmountWinFspContext {
        drive_id: DriveId,
        drive_name: String,
        vfs: Arc<VirtualFileSystem>,
        rt: Handle,
        created_at: DateTime<Utc>,
    }

    impl AllmountWinFspContext {
        fn normalize_win_path(raw: &U16CStr) -> String {
            let s = raw.to_string_lossy();
            s.replace('\\', "/")
        }

        fn to_filetime(dt: DateTime<Utc>) -> u64 {
            const EPOCH_DIFF_SECS: i64 = 11_644_473_600;
            let secs = dt.timestamp().saturating_add(EPOCH_DIFF_SECS).max(0) as u64;
            let nanos = u64::from(dt.timestamp_subsec_nanos());
            secs.saturating_mul(10_000_000)
                .saturating_add(nanos / 100)
        }

        fn fill_file_info_from_node(node: &VfsNode, out: &mut FileInfo) {
            out.file_attributes = if node.kind == NodeKind::Folder {
                FILE_ATTRIBUTE_DIRECTORY.0
            } else {
                FILE_ATTRIBUTE_NORMAL.0
            };
            out.file_size = node.size_bytes;
            out.allocation_size = node.size_bytes.div_ceil(4096).saturating_mul(4096);
            out.creation_time = Self::to_filetime(node.created_at);
            out.last_access_time = Self::to_filetime(node.modified_at);
            out.last_write_time = Self::to_filetime(node.modified_at);
            out.change_time = Self::to_filetime(node.modified_at);
            out.index_number = node.id.0.as_u128() as u64;
            out.hard_links = 0;
            out.ea_size = 0;
        }

        fn fill_root_info(&self, out: &mut FileInfo) {
            let ft = Self::to_filetime(self.created_at);
            out.file_attributes = FILE_ATTRIBUTE_DIRECTORY.0;
            out.file_size = 0;
            out.allocation_size = 0;
            out.creation_time = ft;
            out.last_access_time = ft;
            out.last_write_time = ft;
            out.change_time = ft;
            out.index_number = 1;
            out.hard_links = 0;
            out.ea_size = 0;
        }

        fn map_err(err: AllmountError) -> winfsp::FspError {
            match err {
                AllmountError::NotFound(_) => STATUS_OBJECT_NAME_NOT_FOUND.into(),
                AllmountError::AlreadyExists(_) => STATUS_OBJECT_NAME_COLLISION.into(),
                AllmountError::InvalidPath(_) | AllmountError::InvalidInput(_) => {
                    STATUS_INVALID_PARAMETER.into()
                }
                AllmountError::Io(io_err) => io_err.into(),
                _ => STATUS_UNEXPECTED_IO_ERROR.into(),
            }
        }

        fn ensure_staged_writer(&self, context: &AllmountFileContext) -> winfsp::Result<()> {
            let mut guard = context
                .staged_file
                .lock()
                .map_err(|_| winfsp::FspError::from(STATUS_UNEXPECTED_IO_ERROR))?;
            if guard.is_some() {
                return Ok(());
            }
            let staged_path = context
                .staged_write_path
                .clone()
                .ok_or_else(|| winfsp::FspError::from(STATUS_UNEXPECTED_IO_ERROR))?;
            if let Some(parent) = staged_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if !staged_path.exists() {
                // If an existing file is being modified in place, hydrate staging from cache/remote first.
                if let Ok(Some(node)) = self.vfs.resolve_path(self.drive_id, &context.vfs_path) {
                    if let Ok(cached) = self
                        .rt
                        .block_on(self.vfs.open_file_cached(self.drive_id, node.id))
                    {
                        std::fs::copy(cached, &staged_path)?;
                    }
                }
            }
            let file = std::fs::OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .open(&staged_path)?;
            *guard = Some(file);
            Ok(())
        }
    }

    impl FileSystemContext for AllmountWinFspContext {
        type FileContext = AllmountFileContext;

        fn get_security_by_name(
            &self,
            file_name: &U16CStr,
            _security_descriptor: Option<&mut [c_void]>,
            _reparse_point_resolver: impl FnOnce(&U16CStr) -> Option<FileSecurity>,
        ) -> winfsp::Result<FileSecurity> {
            let vfs_path = Self::normalize_win_path(file_name);
            let node = self
                .vfs
                .resolve_path(self.drive_id, &vfs_path)
                .map_err(Self::map_err)?;
            let attributes = match node {
                None => FILE_ATTRIBUTE_DIRECTORY.0,
                Some(n) if n.kind == NodeKind::Folder => FILE_ATTRIBUTE_DIRECTORY.0,
                Some(_) => FILE_ATTRIBUTE_NORMAL.0,
            };
            Ok(FileSecurity {
                reparse: false,
                sz_security_descriptor: 0,
                attributes,
            })
        }

        fn open(
            &self,
            file_name: &U16CStr,
            create_options: u32,
            _granted_access: u32,
            file_info: &mut OpenFileInfo,
        ) -> winfsp::Result<Self::FileContext> {
            let vfs_path = Self::normalize_win_path(file_name);
            let node_opt = self
                .vfs
                .resolve_path(self.drive_id, &vfs_path)
                .map_err(Self::map_err)?;

            match node_opt {
                None => {
                    if (create_options & FILE_NON_DIRECTORY_FILE) != 0 {
                        return Err(winfsp::FspError::from(STATUS_UNEXPECTED_IO_ERROR));
                    }
                    self.fill_root_info(file_info.as_mut());
                    Ok(AllmountFileContext {
                        vfs_path,
                        is_dir: true,
                        dir_buffer: DirBuffer::new(),
                        staged_write_path: None,
                        staged_file: Mutex::new(None),
                        dirty: AtomicBool::new(false),
                        delete_on_cleanup: AtomicBool::new(false),
                    })
                }
                Some(node) => {
                    let is_dir = node.kind == NodeKind::Folder;
                    if is_dir && (create_options & FILE_NON_DIRECTORY_FILE) != 0 {
                        return Err(STATUS_UNEXPECTED_IO_ERROR.into());
                    }
                    if !is_dir && (create_options & FILE_DIRECTORY_FILE) != 0 {
                        return Err(STATUS_NOT_A_DIRECTORY.into());
                    }
                    Self::fill_file_info_from_node(&node, file_info.as_mut());
                    let staged_write_path = if is_dir {
                        None
                    } else {
                        Some(
                            self.vfs
                                .staging_dir()
                                .join(format!("winfsp_{}.tmp", Uuid::new_v4())),
                        )
                    };
                    Ok(AllmountFileContext {
                        vfs_path,
                        is_dir,
                        dir_buffer: DirBuffer::new(),
                        staged_write_path,
                        staged_file: Mutex::new(None),
                        dirty: AtomicBool::new(false),
                        delete_on_cleanup: AtomicBool::new(false),
                    })
                }
            }
        }

        fn close(&self, context: Self::FileContext) {
            drop(context.staged_file);
            if let Some(staged) = context.staged_write_path {
                if staged.exists() {
                    let _ = std::fs::remove_file(staged);
                }
            }
        }

        fn create(
            &self,
            file_name: &U16CStr,
            create_options: u32,
            _granted_access: u32,
            _file_attributes: u32,
            _security_descriptor: Option<&[c_void]>,
            _allocation_size: u64,
            _extra_buffer: Option<&[u8]>,
            _extra_buffer_is_reparse_point: bool,
            file_info: &mut OpenFileInfo,
        ) -> winfsp::Result<Self::FileContext> {
            let vfs_path = Self::normalize_win_path(file_name);
            let is_dir = (create_options & FILE_DIRECTORY_FILE) != 0;

            if is_dir {
                let node = self
                    .rt
                    .block_on(self.vfs.create_folder_by_path(self.drive_id, &vfs_path))
                    .map_err(Self::map_err)?;
                Self::fill_file_info_from_node(&node, file_info.as_mut());
                return Ok(AllmountFileContext {
                    vfs_path,
                    is_dir: true,
                    dir_buffer: DirBuffer::new(),
                    staged_write_path: None,
                    staged_file: Mutex::new(None),
                    dirty: AtomicBool::new(false),
                    delete_on_cleanup: AtomicBool::new(false),
                });
            }

            // Validate path & parent existence before creating a staged file.
            let _ = self
                .vfs
                .resolve_parent_and_name(self.drive_id, &vfs_path)
                .map_err(Self::map_err)?;

            let staged_path = self
                .vfs
                .staging_dir()
                .join(format!("winfsp_{}.tmp", Uuid::new_v4()));
            if let Some(parent) = staged_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .read(true)
                .write(true)
                .open(&staged_path)?;

            let ft = Self::to_filetime(Utc::now());
            let info = file_info.as_mut();
            info.file_attributes = FILE_ATTRIBUTE_NORMAL.0;
            info.file_size = 0;
            info.allocation_size = 0;
            info.creation_time = ft;
            info.last_access_time = ft;
            info.last_write_time = ft;
            info.change_time = ft;

            Ok(AllmountFileContext {
                vfs_path,
                is_dir: false,
                dir_buffer: DirBuffer::new(),
                staged_write_path: Some(staged_path),
                staged_file: Mutex::new(Some(file)),
                dirty: AtomicBool::new(true),
                delete_on_cleanup: AtomicBool::new(false),
            })
        }

        fn cleanup(&self, context: &Self::FileContext, _file_name: Option<&U16CStr>, flags: u32) {
            let should_delete = context.delete_on_cleanup.load(Ordering::SeqCst) || (flags & 1) != 0;
            if let Ok(mut guard) = context.staged_file.lock() {
                if let Some(ref mut f) = *guard {
                    let _ = f.flush();
                }
                *guard = None;
            }

            if should_delete {
                if let Some(ref staged) = context.staged_write_path {
                    let _ = std::fs::remove_file(staged);
                }
                if let Ok(Some(node)) = self.vfs.resolve_path(self.drive_id, &context.vfs_path) {
                    if let Err(err) =
                        self.rt
                            .block_on(self.vfs.delete_node(self.drive_id, node.id, true))
                    {
                        warn!(drive_id = %self.drive_id, path = %context.vfs_path, %err, "WinFsp cleanup delete failed");
                    }
                }
                return;
            }

            if !context.is_dir && context.dirty.swap(false, Ordering::SeqCst) {
                if let Some(ref staged_path) = context.staged_write_path {
                    if staged_path.exists() {
                        debug!(drive_id = %self.drive_id, path = %context.vfs_path, "Committing staged WinFsp write to VFS/Telegram");
                        if let Err(err) = self.rt.block_on(self.vfs.commit_staged_file(
                            self.drive_id,
                            &context.vfs_path,
                            staged_path,
                        )) {
                            warn!(drive_id = %self.drive_id, path = %context.vfs_path, %err, "Failed to commit staged file");
                        }
                        let _ = std::fs::remove_file(staged_path);
                    }
                }
            }
        }

        fn flush(
            &self,
            context: Option<&Self::FileContext>,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<()> {
            if let Some(ctx) = context {
                if let Ok(mut guard) = ctx.staged_file.lock() {
                    if let Some(ref mut f) = *guard {
                        f.flush()?;
                    }
                }
                self.get_file_info(ctx, file_info)?;
            }
            Ok(())
        }

        fn get_file_info(
            &self,
            context: &Self::FileContext,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<()> {
            if context.dirty.load(Ordering::SeqCst) {
                if let Some(ref staged) = context.staged_write_path {
                    if let Ok(meta) = std::fs::metadata(staged) {
                        let ft = Self::to_filetime(Utc::now());
                        file_info.file_attributes = FILE_ATTRIBUTE_NORMAL.0;
                        file_info.file_size = meta.len();
                        file_info.allocation_size = meta.len().div_ceil(4096).saturating_mul(4096);
                        file_info.creation_time = ft;
                        file_info.last_access_time = ft;
                        file_info.last_write_time = ft;
                        file_info.change_time = ft;
                        return Ok(());
                    }
                }
            }
            let node_opt = self
                .vfs
                .resolve_path(self.drive_id, &context.vfs_path)
                .map_err(Self::map_err)?;
            match node_opt {
                None => self.fill_root_info(file_info),
                Some(node) => Self::fill_file_info_from_node(&node, file_info),
            }
            Ok(())
        }

        fn overwrite(
            &self,
            context: &Self::FileContext,
            _file_attributes: u32,
            _replace_file_attributes: bool,
            _allocation_size: u64,
            _extra_buffer: Option<&[u8]>,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<()> {
            self.ensure_staged_writer(context)?;
            if let Ok(mut guard) = context.staged_file.lock() {
                if let Some(ref mut f) = *guard {
                    f.set_len(0)?;
                    f.seek(SeekFrom::Start(0))?;
                }
            }
            context.dirty.store(true, Ordering::SeqCst);
            self.get_file_info(context, file_info)
        }

        fn read_directory(
            &self,
            context: &Self::FileContext,
            _pattern: Option<&U16CStr>,
            marker: DirMarker,
            buffer: &mut [u8],
        ) -> winfsp::Result<u32> {
            if !context.is_dir {
                return Err(STATUS_NOT_A_DIRECTORY.into());
            }
            if marker.is_none() {
                let lock = context.dir_buffer.acquire(true, None)?;
                let folder_node = self
                    .vfs
                    .resolve_path(self.drive_id, &context.vfs_path)
                    .map_err(Self::map_err)?;
                let folder_id = folder_node.as_ref().map(|n| n.id);
                let children = self
                    .rt
                    .block_on(self.vfs.list_directory(self.drive_id, folder_id))
                    .map_err(Self::map_err)?;

                let mut dot = DirInfo::<255>::new();
                dot.set_name(".")?;
                match folder_node {
                    Some(ref n) => Self::fill_file_info_from_node(n, dot.file_info_mut()),
                    None => self.fill_root_info(dot.file_info_mut()),
                }
                lock.write(&mut dot)?;

                let mut dotdot = DirInfo::<255>::new();
                dotdot.set_name("..")?;
                self.fill_root_info(dotdot.file_info_mut());
                lock.write(&mut dotdot)?;

                for child in children {
                    let mut entry = DirInfo::<255>::new();
                    if entry.set_name(&child.name).is_ok() {
                        Self::fill_file_info_from_node(&child, entry.file_info_mut());
                        if lock.write(&mut entry).is_err() {
                            break;
                        }
                    }
                }
            }
            Ok(context.dir_buffer.read(marker, buffer))
        }

        fn rename(
            &self,
            _context: &Self::FileContext,
            file_name: &U16CStr,
            new_file_name: &U16CStr,
            replace_if_exists: bool,
        ) -> winfsp::Result<()> {
            let old_path = Self::normalize_win_path(file_name);
            let new_path = Self::normalize_win_path(new_file_name);
            self.rt
                .block_on(self.vfs.move_or_rename_by_path(
                    self.drive_id,
                    &old_path,
                    &new_path,
                    replace_if_exists,
                ))
                .map_err(Self::map_err)?;
            Ok(())
        }

        fn set_basic_info(
            &self,
            context: &Self::FileContext,
            _file_attributes: u32,
            _creation_time: u64,
            _last_access_time: u64,
            _last_write_time: u64,
            _last_change_time: u64,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<()> {
            self.get_file_info(context, file_info)
        }

        fn set_delete(
            &self,
            context: &Self::FileContext,
            _file_name: &U16CStr,
            delete_file: bool,
        ) -> winfsp::Result<()> {
            if delete_file && context.is_dir {
                if let Ok(Some(node)) = self.vfs.resolve_path(self.drive_id, &context.vfs_path) {
                    let non_empty = self
                        .vfs
                        .has_children(self.drive_id, node.id)
                        .map_err(Self::map_err)?;
                    if non_empty {
                        return Err(STATUS_DIRECTORY_NOT_EMPTY.into());
                    }
                }
            }
            context
                .delete_on_cleanup
                .store(delete_file, Ordering::SeqCst);
            Ok(())
        }

        fn set_file_size(
            &self,
            context: &Self::FileContext,
            new_size: u64,
            set_allocation_size: bool,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<()> {
            if !set_allocation_size {
                self.ensure_staged_writer(context)?;
                if let Ok(mut guard) = context.staged_file.lock() {
                    if let Some(ref mut f) = *guard {
                        f.set_len(new_size)?;
                    }
                }
                context.dirty.store(true, Ordering::SeqCst);
            }
            self.get_file_info(context, file_info)
        }

        fn read(
            &self,
            context: &Self::FileContext,
            buffer: &mut [u8],
            offset: u64,
        ) -> winfsp::Result<u32> {
            if context.is_dir {
                return Err(STATUS_UNEXPECTED_IO_ERROR.into());
            }
            if context.dirty.load(Ordering::SeqCst) {
                if let Ok(mut guard) = context.staged_file.lock() {
                    if let Some(ref mut f) = *guard {
                        f.seek(SeekFrom::Start(offset))?;
                        let n = f.read(buffer)?;
                        return Ok(n as u32);
                    }
                }
            }

            let node = self
                .vfs
                .resolve_path(self.drive_id, &context.vfs_path)
                .map_err(Self::map_err)?
                .ok_or_else(|| winfsp::FspError::from(STATUS_OBJECT_NAME_NOT_FOUND))?;
            let cached_path = self
                .rt
                .block_on(self.vfs.open_file_cached(self.drive_id, node.id))
                .map_err(Self::map_err)?;

            let mut file = std::fs::File::open(cached_path)?;
            file.seek(SeekFrom::Start(offset))?;
            let n = file.read(buffer)?;
            Ok(n as u32)
        }

        fn write(
            &self,
            context: &Self::FileContext,
            buffer: &[u8],
            offset: u64,
            write_to_eof: bool,
            constrained_io: bool,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<u32> {
            if context.is_dir {
                return Err(STATUS_UNEXPECTED_IO_ERROR.into());
            }
            self.ensure_staged_writer(context)?;
            let written = {
                let mut guard = context
                    .staged_file
                    .lock()
                    .map_err(|_| winfsp::FspError::from(STATUS_UNEXPECTED_IO_ERROR))?;
                let file = guard
                    .as_mut()
                    .ok_or_else(|| winfsp::FspError::from(STATUS_UNEXPECTED_IO_ERROR))?;
                if write_to_eof {
                    file.seek(SeekFrom::End(0))?;
                } else if constrained_io {
                    let len = file.metadata()?.len();
                    if offset >= len {
                        return Ok(0);
                    }
                    file.seek(SeekFrom::Start(offset))?;
                } else {
                    file.seek(SeekFrom::Start(offset))?;
                }
                let max_len = if constrained_io {
                    let len = file.metadata()?.len();
                    (len.saturating_sub(offset) as usize).min(buffer.len())
                } else {
                    buffer.len()
                };
                file.write(&buffer[..max_len])?
            };
            context.dirty.store(true, Ordering::SeqCst);
            self.get_file_info(context, file_info)?;
            Ok(written as u32)
        }

        fn get_volume_info(&self, out_volume_info: &mut VolumeInfo) -> winfsp::Result<()> {
            // Expose a clean virtual quota indicator and preserve the user-configured drive name.
            out_volume_info.total_size = 1024 * 1024 * 1024 * 1024;
            out_volume_info.free_size = 512 * 1024 * 1024 * 1024;
            out_volume_info.set_volume_label(&self.drive_name);
            Ok(())
        }
    }

    pub struct MountedWindowsDrive {
        drive_letter: char,
        host: FileSystemHost<AllmountWinFspContext>,
    }

    impl MountedWindowsDrive {
        pub fn mount(
            drive_id: DriveId,
            drive_name: String,
            drive_letter: char,
            vfs: Arc<VirtualFileSystem>,
            rt: Handle,
        ) -> Result<Self> {
            ensure_winfsp_initialized()?;
            let letter = drive_letter.to_ascii_uppercase();
            if !letter.is_ascii_alphabetic() {
                return Err(AllmountError::InvalidInput(format!(
                    "invalid Windows drive letter '{drive_letter}'"
                )));
            }
            let mount_point = format!("{letter}:");

            let mut params = VolumeParams::new();
            params
                .sector_size(4096)
                .sectors_per_allocation_unit(1)
                .max_component_length(255)
                .volume_creation_time(AllmountWinFspContext::to_filetime(Utc::now()))
                .volume_serial_number((drive_id.0.as_u128() & 0xFFFF_FFFF) as u32)
                .case_sensitive_search(false)
                .case_preserved_names(true)
                .unicode_on_disk(true)
                .persistent_acls(false)
                .post_cleanup_when_modified_only(true)
                .filesystem_name("ALLMOUNT");

            let ctx = AllmountWinFspContext {
                drive_id,
                drive_name: drive_name.clone(),
                vfs,
                rt,
                created_at: Utc::now(),
            };

            let mut host: FileSystemHost<AllmountWinFspContext> =
                FileSystemHost::new(params, ctx).map_err(|e| {
                    AllmountError::Platform(format!("failed to create WinFsp host: {e}"))
                })?;
            host.mount(&mount_point).map_err(|e| {
                AllmountError::Platform(format!(
                    "failed to mount drive '{drive_name}' at {mount_point}: {e}"
                ))
            })?;
            host.start().map_err(|e| {
                AllmountError::Platform(format!(
                    "failed to start WinFsp dispatcher for {mount_point}: {e}"
                ))
            })?;

            info!(%drive_id, %mount_point, %drive_name, "Mounted ALLMOUNT drive in Windows File Explorer");
            Ok(Self {
                drive_letter: letter,
                host,
            })
        }

        pub fn drive_letter(&self) -> char {
            self.drive_letter
        }

        pub fn unmount(mut self) {
            self.host.unmount();
            self.host.stop();
            info!(drive_letter = %self.drive_letter, "Unmounted Windows drive");
        }
    }
}

#[cfg(windows)]
pub use winfsp_fs::{ensure_winfsp_initialized, MountedWindowsDrive};

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use allmount_cache_engine::CacheEngine;
    use allmount_core::{
        AccountId, AccountRecord, AccountStatus, AllmountError, AppPaths, DriveId, DriveRecord,
        DriveStatus, MountConfig, ProviderKind, RemoteEntry, RemoteFileRef, Result,
        StorageProvider, TransferProgress,
    };
    use allmount_database::Database;
    use allmount_transfer_engine::TransferEngine;
    use allmount_virtual_filesystem::VirtualFileSystem;
    use async_trait::async_trait;
    use chrono::Utc;
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::sync::{broadcast, mpsc};

    struct TestProvider {
        next_id: AtomicI64,
        data: tokio::sync::Mutex<HashMap<i64, Vec<u8>>>,
    }

    #[async_trait]
    impl StorageProvider for TestProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Telegram
        }
        async fn is_account_connected(&self, _: AccountId) -> bool {
            true
        }
        async fn ensure_drive_container(&self, _: AccountId, _: &str, e: Option<&str>) -> Result<String> {
            Ok(e.unwrap_or("-1001").to_string())
        }
        async fn upload_file(
            &self,
            _: AccountId,
            _: &str,
            local_path: &Path,
            remote_file_name: &str,
            _: &str,
            progress_tx: mpsc::UnboundedSender<TransferProgress>,
        ) -> Result<RemoteFileRef> {
            let bytes = tokio::fs::read(local_path).await?;
            let len = bytes.len() as u64;
            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            self.data.lock().await.insert(id, bytes);
            let _ = progress_tx.send(TransferProgress {
                transferred_bytes: len,
                total_bytes: len,
            });
            Ok(RemoteFileRef {
                message_id: id,
                file_id: format!("f{id}"),
                unique_id: format!("u{id}"),
                size_bytes: len,
                file_name: remote_file_name.to_string(),
            })
        }
        async fn download_file(
            &self,
            _: AccountId,
            _: &str,
            remote_ref: &RemoteFileRef,
            destination_path: &Path,
            progress_tx: mpsc::UnboundedSender<TransferProgress>,
        ) -> Result<()> {
            let guard = self.data.lock().await;
            let bytes = guard
                .get(&remote_ref.message_id)
                .ok_or_else(|| AllmountError::NotFound("missing".into()))?;
            tokio::fs::write(destination_path, bytes).await?;
            let len = bytes.len() as u64;
            let _ = progress_tx.send(TransferProgress {
                transferred_bytes: len,
                total_bytes: len,
            });
            Ok(())
        }
        async fn delete_remote_file(&self, _: AccountId, _: &str, message_id: i64) -> Result<()> {
            self.data.lock().await.remove(&message_id);
            Ok(())
        }
        async fn list_remote_entries(&self, _: AccountId, _: &str) -> Result<Vec<RemoteEntry>> {
            Ok(vec![])
        }
    }

    fn pick_free_drive_letter() -> Option<char> {
        ('Q'..='Z')
            .rev()
            .find(|c| !Path::new(&format!("{c}:\\")).exists())
    }

    #[test]
    fn real_winfsp_mount_read_write_rename_delete() {
        let Some(letter) = pick_free_drive_letter() else {
            panic!("no free drive letter in Q..=Z for WinFsp test");
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("allmount_winfsp_test_{nanos}"));
        let paths = AppPaths::new(&root);
        paths.ensure_dirs().unwrap();

        let db = Database::open(&paths.db_path).unwrap();
        let (event_tx, _) = broadcast::channel(64);
        let cache = CacheEngine::new(&paths.cache_dir, &paths.staging_dir, 64, 60).unwrap();
        let transfers = TransferEngine::new(db.clone(), event_tx.clone(), 2);
        let vfs = Arc::new(VirtualFileSystem::new(
            paths.clone(),
            db.clone(),
            cache,
            transfers,
            event_tx,
        ));

        let drive_id = DriveId::new();
        rt.block_on(async {
            vfs.register_provider(Arc::new(TestProvider {
                next_id: AtomicI64::new(1),
                data: tokio::sync::Mutex::new(HashMap::new()),
            }))
            .await;
            let acc = AccountRecord {
                id: AccountId::new(),
                provider: ProviderKind::Telegram,
                display_name: "WinFspTest".into(),
                username: None,
                phone_masked: None,
                telegram_user_id: Some(1),
                session_dir: paths.accounts_dir.join("a"),
                status: AccountStatus::Connected,
                created_at: Utc::now(),
                last_connected_at: None,
            };
            db.upsert_account(&acc).unwrap();
            db.upsert_drive(&DriveRecord {
                id: drive_id,
                name: "ALLMOUNT TEST".into(),
                provider: ProviderKind::Telegram,
                account_id: acc.id,
                remote_container_id: "-1001".into(),
                mount_config: MountConfig {
                    windows_drive_letter: Some(letter),
                    ..Default::default()
                },
                status: DriveStatus::Disconnected,
                status_message: None,
                created_at: Utc::now(),
                last_activity_at: None,
            })
            .unwrap();
        });

        let mounted = MountedWindowsDrive::mount(
            drive_id,
            "ALLMOUNT TEST".into(),
            letter,
            Arc::clone(&vfs),
            rt.handle().clone(),
        )
        .expect("WinFsp mount must succeed");

        let drive_root = format!("{letter}:\\");
        let dir_path = format!("{drive_root}Projects");
        std::fs::create_dir(&dir_path).expect("create dir on WinFsp drive");
        let file_path = format!("{dir_path}\\note.txt");
        std::fs::write(&file_path, b"Hello Windows Explorer via WinFsp!").expect("write file");
        let read_back = std::fs::read_to_string(&file_path).expect("read file back");
        assert_eq!(read_back, "Hello Windows Explorer via WinFsp!");

        let renamed_path = format!("{dir_path}\\renamed.txt");
        std::fs::rename(&file_path, &renamed_path).expect("rename file");
        let entries: Vec<_> = std::fs::read_dir(&dir_path)
            .expect("read_dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(entries.contains(&"renamed.txt".to_string()));

        std::fs::remove_file(&renamed_path).expect("delete file");
        std::fs::remove_dir(&dir_path).expect("delete empty dir");

        mounted.unmount();
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(not(windows))]
pub fn ensure_winfsp_initialized() -> allmount_core::Result<()> {
    Err(allmount_core::AllmountError::Platform(
        "WinFsp is only supported on Windows".into(),
    ))
}
