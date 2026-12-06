use std::fs::{self, DirBuilder};
use std::io::{self, Write};
use std::path::Path;

use rand::Rng;

pub fn create_directory(path: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    protect_path(path)
}

pub fn protect_path(path: &Path) -> io::Result<()> {
    let kind = fs::symlink_metadata(path)?.file_type();
    if !(kind.is_dir() || kind.is_file()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Private storage requires a regular file or directory.",
        ));
    }
    platform::protect_path(path, kind.is_dir())
}

pub fn write_private_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    write_private_atomic(path, contents, false)
}

pub(crate) fn write_private_atomic(path: &Path, contents: &[u8], replace: bool) -> io::Result<()> {
    let directory = path.parent().expect("private file must have a parent");
    let temporary = directory.join(format!(".{:032x}.tmp", rand::rng().random::<u128>()));
    write_private(&temporary, contents)?;
    let result = platform::publish(&temporary, path, replace);
    let _ = fs::remove_file(&temporary);
    if result.is_ok() {
        platform::sync_directory(directory);
    }
    result
}

fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = platform::create_private_file(path)?;
    let result = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

#[cfg(unix)]
mod platform {
    use std::fs::{self, File};
    use std::io;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::path::Path;

    pub(super) fn protect_path(path: &Path, directory: bool) -> io::Result<()> {
        let mode = if directory { 0o700 } else { 0o600 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }

    pub(super) fn create_private_file(path: &Path) -> io::Result<File> {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
    }

    pub(super) fn publish(source: &Path, destination: &Path, replace: bool) -> io::Result<()> {
        if replace {
            fs::rename(source, destination)
        } else {
            fs::hard_link(source, destination)
        }
    }

    pub(super) fn sync_directory(path: &Path) {
        let _ = File::open(path).and_then(|directory| directory.sync_all());
    }
}

#[cfg(windows)]
mod platform {
    use std::fs::File;
    use std::io;
    use std::mem::{MaybeUninit, size_of};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{
        ERROR_SUCCESS, GENERIC_ALL, GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        EXPLICIT_ACCESS_W, SE_FILE_OBJECT, SET_ACCESS, SetEntriesInAclW, SetNamedSecurityInfoW,
        TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
    };
    use windows_sys::Win32::Security::{
        ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, GetTokenInformation,
        InitializeSecurityDescriptor, OBJECT_INHERIT_ACE, PROTECTED_DACL_SECURITY_INFORMATION,
        SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SetSecurityDescriptorControl,
        SetSecurityDescriptorDacl, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, MOVEFILE_REPLACE_EXISTING,
        MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn with_current_user_acl<T>(
        directory: bool,
        action: impl FnOnce(*mut ACL) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut token = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenProcessToken returned an owned handle.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut size = 0;
        unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size) };
        let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: GetTokenInformation initialized an aligned TOKEN_USER and its SID.
        let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: GENERIC_ALL,
            grfAccessMode: SET_ACCESS,
            grfInheritance: if directory {
                OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
            } else {
                0
            },
            Trustee: TRUSTEE_W {
                pMultipleTrustee: null_mut(),
                MultipleTrusteeOperation: 0,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: sid.cast(),
            },
        };
        let mut acl = null_mut();
        let status = unsafe { SetEntriesInAclW(1, &entry, null(), &mut acl) };
        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let result = action(acl);
        unsafe { LocalFree(acl.cast()) };
        result
    }

    pub(super) fn protect_path(path: &Path, directory: bool) -> io::Result<()> {
        let mut name = wide_path(path)?;
        with_current_user_acl(directory, |acl| {
            let status = unsafe {
                SetNamedSecurityInfoW(
                    name.as_mut_ptr(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    acl,
                    null_mut(),
                )
            };
            if status == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(io::Error::from_raw_os_error(status as i32))
            }
        })
    }

    pub(super) fn create_private_file(path: &Path) -> io::Result<File> {
        let name = wide_path(path)?;
        with_current_user_acl(false, |acl| {
            let mut descriptor = MaybeUninit::<SECURITY_DESCRIPTOR>::uninit();
            let descriptor = descriptor.as_mut_ptr().cast();
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            // SAFETY: The descriptor and DACL remain live for the CreateFileW call.
            let handle = unsafe {
                if InitializeSecurityDescriptor(descriptor, SECURITY_DESCRIPTOR_REVISION) == 0
                    || SetSecurityDescriptorDacl(descriptor, 1, acl, 0) == 0
                    || SetSecurityDescriptorControl(
                        descriptor,
                        SE_DACL_PROTECTED,
                        SE_DACL_PROTECTED,
                    ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_WRITE,
                    0,
                    &attributes,
                    CREATE_NEW,
                    FILE_ATTRIBUTE_NORMAL,
                    null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                Err(io::Error::last_os_error())
            } else {
                // SAFETY: CreateFileW returned an owned handle.
                Ok(unsafe { File::from_raw_handle(handle) })
            }
        })
    }

    pub(super) fn publish(source: &Path, destination: &Path, replace: bool) -> io::Result<()> {
        let source = wide_path(source)?;
        let destination = wide_path(destination)?;
        let mut flags = MOVEFILE_WRITE_THROUGH;
        if replace {
            flags |= MOVEFILE_REPLACE_EXISTING;
        }
        if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), flags) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub(super) fn sync_directory(_path: &Path) {}

    fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
        let mut name = path.as_os_str().encode_wide().collect::<Vec<_>>();
        if name.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid Windows path.",
            ));
        }
        name.push(0);
        Ok(name)
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    use std::fs::File;
    use std::io;
    use std::path::Path;

    fn unsupported<T>() -> io::Result<T> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Private storage requires Unix or Windows permissions.",
        ))
    }

    pub(super) fn protect_path(_path: &Path, _directory: bool) -> io::Result<()> {
        unsupported()
    }

    pub(super) fn create_private_file(_path: &Path) -> io::Result<File> {
        unsupported()
    }

    pub(super) fn publish(_source: &Path, _destination: &Path, _replace: bool) -> io::Result<()> {
        unsupported()
    }

    pub(super) fn sync_directory(_path: &Path) {}
}

#[cfg(all(test, windows))]
mod tests {
    use std::fs;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL_SIZE_INFORMATION, AclSizeInformation,
        CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation,
        GetTokenInformation, OBJECT_INHERIT_ACE, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::{create_directory, write_private_new};

    fn current_user_sid_bytes() -> Vec<u8> {
        let mut token = null_mut();
        assert_ne!(
            unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) },
            0
        );
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut size = 0;
        unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size) };
        let mut buffer = vec![0u8; size as usize];
        assert_ne!(
            unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    TokenUser,
                    buffer.as_mut_ptr().cast(),
                    size,
                    &mut size,
                )
            },
            0
        );
        buffer
    }

    fn inspect_dacl(path: &Path) -> Vec<(u8, bool)> {
        let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
        wide.push(0);
        let mut dacl = null_mut();
        let mut descriptor = null_mut();
        let status = unsafe {
            GetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(status, ERROR_SUCCESS);
        assert!(!dacl.is_null());

        let mut size_info = ACL_SIZE_INFORMATION {
            AceCount: 0,
            AclBytesInUse: 0,
            AclBytesFree: 0,
        };
        assert_ne!(
            unsafe {
                GetAclInformation(
                    dacl,
                    (&raw mut size_info).cast(),
                    size_of::<ACL_SIZE_INFORMATION>() as u32,
                    AclSizeInformation,
                )
            },
            0
        );

        let token_user_buf = current_user_sid_bytes();
        let current_sid = unsafe { (*token_user_buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let mut aces = Vec::new();
        for index in 0..size_info.AceCount {
            let mut ace_ptr = null_mut();
            assert_ne!(unsafe { GetAce(dacl, index, &mut ace_ptr) }, 0);
            let header = unsafe { &*ace_ptr.cast::<ACE_HEADER>() };
            let allowed = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
            let sid_ptr = (&raw const allowed.SidStart).cast_mut().cast();
            let is_current_user = unsafe { EqualSid(sid_ptr, current_sid) } != 0;
            aces.push((header.AceFlags, is_current_user));
        }
        unsafe { LocalFree(descriptor) };
        aces
    }

    #[test]
    fn protected_directory_inherits_current_user_acl_to_children() {
        let root = tempfile::tempdir().unwrap();
        let protected = root.path().join("protected");
        create_directory(&protected).unwrap();

        let dir_aces = inspect_dacl(&protected);
        assert!(!dir_aces.is_empty());
        assert!(
            dir_aces.iter().all(|(_, is_current_user)| *is_current_user),
            "directory DACL must only contain current user ACEs"
        );
        let inherit_mask = (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE) as u8;
        assert!(
            dir_aces
                .iter()
                .any(|(flags, _)| (flags & inherit_mask) == inherit_mask),
            "directory ACE must enable OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE"
        );

        let wal_file = protected.join("tracejit.db-wal");
        fs::write(&wal_file, b"wal-bytes").unwrap();
        let wal_aces = inspect_dacl(&wal_file);
        assert!(!wal_aces.is_empty());
        assert!(
            wal_aces.iter().all(|(_, is_current_user)| *is_current_user),
            "child file must only have current user ACEs"
        );

        let child_dir = protected.join("keys");
        fs::create_dir(&child_dir).unwrap();
        let child_dir_aces = inspect_dacl(&child_dir);
        assert!(!child_dir_aces.is_empty());
        assert!(
            child_dir_aces
                .iter()
                .all(|(_, is_current_user)| *is_current_user)
        );
        assert!(
            child_dir_aces
                .iter()
                .any(|(flags, _)| (flags & inherit_mask) == inherit_mask)
        );

        let private_file = protected.join("secret.key");
        write_private_new(&private_file, b"secret").unwrap();
        let file_aces = inspect_dacl(&private_file);
        assert!(!file_aces.is_empty());
        assert!(
            file_aces
                .iter()
                .all(|(_, is_current_user)| *is_current_user)
        );
        assert!(
            file_aces
                .iter()
                .all(|(flags, _)| (flags & inherit_mask) == 0)
        );
    }
}
