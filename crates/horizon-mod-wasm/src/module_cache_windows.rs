use std::{
    ffi::{OsStr, OsString, c_void},
    fs::{self, File, OpenOptions},
    io,
    mem::{offset_of, size_of},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

const FILE_PERSISTENT_ACLS: u32 = 0x8;
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_RAMDISK: u32 = 6;
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_DENIED_ACE_TYPE: u8 = 1;
const FOREIGN_ACCESS: u32 =
    FILE_GENERIC_READ | FILE_GENERIC_EXECUTE | GENERIC_READ | GENERIC_EXECUTE;

struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: this wrapper exclusively owns a Win32 LocalAlloc-family allocation.
        unsafe { LocalFree(self.0) };
    }
}

struct ProcessUser(Vec<usize>);

impl ProcessUser {
    fn get() -> io::Result<Self> {
        let mut token = null_mut();
        // SAFETY: the process pseudo-handle is valid and token is a writable output.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenProcessToken returned a new owned handle.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut size = 0;
        // SAFETY: a null buffer with length zero queries the required size.
        let result = unsafe {
            GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size)
        };
        let error = io::Error::last_os_error();
        if result == 0 && error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
            return Err(error);
        }
        if (size as usize) < size_of::<TOKEN_USER>() {
            return Err(io::Error::other("invalid process token user size"));
        }
        let mut storage = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        // SAFETY: the aligned buffer covers size bytes and the token remains open.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                storage.as_mut_ptr().cast(),
                size,
                &mut size,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(storage))
    }

    fn sid(&self) -> PSID {
        // SAFETY: GetTokenInformation initialized an aligned TOKEN_USER, including its SID.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    fn sid_string(&self) -> io::Result<String> {
        let mut string = null_mut();
        // SAFETY: the SID is live in self and string is a writable output.
        if unsafe { ConvertSidToStringSidW(self.sid(), &mut string) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let _owner = Local(string.cast());
        let mut length = 0;
        // SAFETY: the returned allocation is NUL-terminated and remains owned above.
        while unsafe { *string.add(length) } != 0 {
            length += 1;
        }
        // SAFETY: length is within the allocation and excludes the terminator.
        String::from_utf16(unsafe { std::slice::from_raw_parts(string, length) })
            .map_err(|_| io::ErrorKind::InvalidData.into())
    }
}

struct Descriptor {
    storage: Local,
    owner: PSID,
    dacl: *mut ACL,
}

impl Descriptor {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let sddl = wide(OsStr::new(sddl))?;
        let mut descriptor = null_mut();
        // SAFETY: sddl is terminated and descriptor is a writable output.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let storage = Local(descriptor);
        let (mut owner, mut dacl) = (null_mut(), null_mut());
        let (mut present, mut defaulted) = (0, 0);
        // SAFETY: the Win32 descriptor is live and the out parameters are writable.
        if unsafe { GetSecurityDescriptorOwner(descriptor, &mut owner, &mut defaulted) } == 0
            || unsafe {
                GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted)
            } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            storage,
            owner,
            dacl,
        })
    }

    fn private(user: &ProcessUser, directory: bool) -> io::Result<Self> {
        let sid = user.sid_string()?;
        let inherit = if directory { "OICI" } else { "" };
        Self::from_sddl(&format!(
            "O:{sid}D:P(A;{inherit};FA;;;{sid})(A;{inherit};FA;;;SY)(A;{inherit};FA;;;BA)"
        ))
    }

    fn read(file: &File) -> io::Result<Self> {
        let (mut owner, mut dacl, mut descriptor) = (null_mut(), null_mut(), null_mut());
        // SAFETY: the File holds the handle and the out parameters are writable. On success
        // owner and dacl point into the returned descriptor allocation.
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut descriptor,
            )
        };
        status_result(status)?;
        Ok(Self {
            storage: Local(descriptor),
            owner,
            dacl,
        })
    }

    fn check(&self, user: &ProcessUser) -> io::Result<()> {
        // SAFETY: both descriptor pointers are null or borrowed from self.storage.
        unsafe { check_descriptor(self.owner, self.dacl, user.sid()) }
    }

    fn protected(&self) -> io::Result<bool> {
        let (mut control, mut revision) = (0, 0);
        // SAFETY: the descriptor is live and both output slots are writable.
        if unsafe { GetSecurityDescriptorControl(self.storage.0, &mut control, &mut revision) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(control & SE_DACL_PROTECTED != 0)
    }

    fn apply_dacl(&self, file: &File, protection: u32) -> io::Result<()> {
        if self.dacl.is_null() {
            return Err(io::Error::other("refusing to set a NULL DACL"));
        }
        // SAFETY: the DACL is borrowed from our descriptor, and file owns the live handle.
        status_result(unsafe {
            SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | protection,
                null_mut(),
                null_mut(),
                self.dacl,
                null(),
            )
        })
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.storage.0,
            bInheritHandle: 0,
        }
    }
}

fn status_result(status: WIN32_ERROR) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

/// SAFETY: owner and dacl are borrowed from a Win32 descriptor, and user is a live TokenUser SID.
unsafe fn check_descriptor(owner: PSID, dacl: *const ACL, user: PSID) -> io::Result<()> {
    // SAFETY: callers keep the descriptor and token buffers live.
    if owner.is_null() || unsafe { IsValidSid(owner) == 0 || !trusted_sid(owner, user) } {
        return Err(io::Error::other("untrusted Windows owner"));
    }
    if dacl.is_null() {
        return Err(io::Error::other("NULL Windows DACL"));
    }
    let invalid_acl = || io::Error::other("invalid Windows DACL");
    // SAFETY: the DACL is supplied by Win32, and the bounds below limit all reads inside it.
    if unsafe { IsValidAcl(dacl) } == 0 {
        return Err(invalid_acl());
    }
    // SAFETY: IsValidAcl validated this complete ACL and its header.
    let acl = unsafe { &*dacl };
    let size = usize::from(acl.AclSize);
    // SAFETY: AclSize is the total size of the validated allocation, including its header.
    let data = unsafe { std::slice::from_raw_parts(dacl.cast::<u8>(), size) };
    let mut remaining = data.get(size_of::<ACL>()..).ok_or_else(invalid_acl)?;
    for _ in 0..acl.AceCount {
        let header = remaining
            .get(..size_of::<ACE_HEADER>())
            .ok_or_else(invalid_acl)?;
        let size = usize::from(u16::from_le_bytes([header[2], header[3]]));
        if size < header.len() || !size.is_multiple_of(size_of::<u32>()) {
            return Err(invalid_acl());
        }
        let (ace, rest) = remaining.split_at_checked(size).ok_or_else(invalid_acl)?;
        remaining = rest;
        match header[0] {
            // Examine inherit-only allows as well. A deny never offsets an unsafe allow.
            ACCESS_ALLOWED_ACE_TYPE => {
                let sid = ace
                    .get(offset_of!(ACCESS_ALLOWED_ACE, SidStart)..)
                    .ok_or_else(invalid_acl)?;
                // The SID has an 8-byte header followed by SubAuthorityCount DWORDs.
                if sid.len() < 8 || sid.len() != 8 + usize::from(sid[1]) * size_of::<u32>() {
                    return Err(invalid_acl());
                }
                let sid = sid.as_ptr().cast_mut().cast();
                // SAFETY: the SID and its subauthorities fit within this ACE.
                if unsafe { IsValidSid(sid) } == 0 {
                    return Err(invalid_acl());
                }
                let mask = u32::from_le_bytes(ace[4..8].try_into().unwrap());
                // SAFETY: both SIDs were supplied by Win32 or validated above.
                if mask & !FOREIGN_ACCESS != 0 && !unsafe { trusted_sid(sid, user) } {
                    return Err(io::Error::other("Windows DACL grants unsafe access"));
                }
            }
            ACCESS_DENIED_ACE_TYPE => {}
            _ => return Err(io::Error::other("unsupported Windows ACE type")),
        }
    }
    Ok(())
}

/// SAFETY: both pointers are valid SIDs for the duration of the calls.
unsafe fn trusted_sid(sid: PSID, user: PSID) -> bool {
    // SAFETY: caller supplies live, valid SIDs.
    unsafe {
        EqualSid(sid, user) != 0
            || IsWellKnownSid(sid, WinLocalSystemSid) != 0
            || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
    }
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut words: Vec<_> = value.encode_wide().collect();
    if words.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "interior NUL"));
    }
    words.push(0);
    Ok(words)
}

fn parent_and_leaf(path: &Path) -> io::Result<(&Path, &OsStr)> {
    let leaf = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok((parent, leaf))
}

fn file_information(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the handle and info is a writable output.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

fn directory_identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    // ReFS needs all 128 bits of the file ID when comparing handles.
    let mut info = FILE_ID_INFO::default();
    // SAFETY: file owns the handle and info has the layout and size for FileIdInfo.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

fn check_directory(file: &File) -> io::Result<()> {
    let info = file_information(file)?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
        != FILE_ATTRIBUTE_DIRECTORY
    {
        return Err(io::Error::other(
            "expected a directory without a reparse point",
        ));
    }
    Ok(())
}

fn check_volume(file: &File) -> io::Result<()> {
    let mut flags = 0;
    // SAFETY: the handle is live and flags is a writable output. Other outputs are optional.
    if unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            null_mut(),
            0,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if flags & FILE_PERSISTENT_ACLS == 0 {
        return Err(io::Error::other(
            "volume does not enforce persistent Windows ACLs",
        ));
    }

    let mut name = vec![0u16; 256];
    loop {
        // SAFETY: file owns the handle and name is writable for the specified length.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                name.as_mut_ptr(),
                name.len() as u32,
                VOLUME_NAME_GUID | FILE_NAME_OPENED,
            )
        } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < name.len() {
            name.truncate(length);
            break;
        }
        name.resize(length + 1, 0);
    }
    // A volume GUID identifies the actual volume even under a mounted folder. Network
    // shares have no volume GUID. The opened name avoids normalizing path components
    // when only the volume is needed.
    let path = PathBuf::from(OsString::from_wide(&name));
    let volume = path.ancestors().last().ok_or(io::ErrorKind::InvalidData)?;
    let volume = wide(volume.as_os_str())?;
    // SAFETY: volume is the NUL-terminated root returned for the owned handle.
    if !matches!(
        unsafe { GetDriveTypeW(volume.as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK
    ) {
        return Err(io::Error::other("cache requires a local Windows volume"));
    }
    Ok(())
}

fn open_directory(path: &Path, access: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

pub(super) fn prepare_folder(root: &Path) -> io::Result<()> {
    let (parent, leaf) = parent_and_leaf(root)?;
    fs::create_dir_all(parent)?;
    let root = parent.canonicalize()?.join(leaf);
    let name = wide(root.as_os_str())?;
    let user = ProcessUser::get()?;
    let private = Descriptor::private(&user, true)?;
    // SAFETY: the name is NUL-terminated and private outlives its SECURITY_ATTRIBUTES.
    if unsafe { CreateDirectoryW(name.as_ptr(), &private.attributes()) } == 0 {
        let why = io::Error::last_os_error();
        if why.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
            return Err(why);
        }
    }

    let access = READ_CONTROL | FILE_READ_ATTRIBUTES;
    let folder = open_directory(&root, access)?;
    check_directory(&folder)?;
    check_volume(&folder)?;
    let descriptor = Descriptor::read(&folder)?;
    descriptor.check(&user)?;
    if !descriptor.protected()? {
        // MAXIMUM_ALLOWED suppresses SetSecurityInfo propagation to existing children.
        // Repairing a folder must not make any previously writable artifact appear trusted.
        let writable = open_directory(&root, access | WRITE_DAC | MAXIMUM_ALLOWED)?;
        check_directory(&writable)?;
        if directory_identity(&writable)? != directory_identity(&folder)? {
            return Err(io::Error::other(
                "cache directory changed during verification",
            ));
        }
        Descriptor::read(&writable)?.check(&user)?;
        private.apply_dacl(&writable, PROTECTED_DACL_SECURITY_INFORMATION)?;
        check_directory(&writable)?;
        check_volume(&writable)?;
        let descriptor = Descriptor::read(&writable)?;
        descriptor.check(&user)?;
        if !descriptor.protected()? {
            return Err(io::Error::other("cache directory DACL is not protected"));
        }
    }
    Ok(())
}

pub(super) fn trusted_entry(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_GENERIC_READ | FILE_GENERIC_EXECUTE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let info = file_information(&file)?;
    // SAFETY: file owns the live handle.
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK
        || info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
    {
        return Err(io::Error::other(
            "entry is not a regular file without a reparse point",
        ));
    }
    if info.nNumberOfLinks != 1 {
        return Err(io::Error::other("entry has multiple hard links"));
    }
    // A cache path can be redirected after startup, so verify the entry's volume too.
    check_volume(&file)?;
    let descriptor = Descriptor::read(&file)?;
    descriptor.check(&ProcessUser::get()?)?;
    // All Windows artifacts are born with protected DACLs. Inherited access may have
    // changed since an existing file was written.
    if !descriptor.protected()? {
        return Err(io::Error::other("entry DACL is not protected"));
    }
    Ok(file)
}

pub(super) fn create_temporary(path: &Path) -> io::Result<File> {
    let (parent, leaf) = parent_and_leaf(path)?;
    let path = parent.canonicalize()?.join(leaf);
    let name = wide(path.as_os_str())?;
    let private = Descriptor::private(&ProcessUser::get()?, false)?;
    // SAFETY: the name is NUL-terminated and private outlives its SECURITY_ATTRIBUTES.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_WRITE,
            0,
            &private.attributes(),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        // ERROR_FILE_EXISTS is AlreadyExists, so the caller retries with a fresh name.
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful CreateFileW returned a new exclusively owned handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

#[cfg(all(test, windows))]
#[path = "module_cache_windows_tests.rs"]
mod tests;
