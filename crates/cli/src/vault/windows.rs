use std::{
    ffi::c_void,
    fs::File,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, absolute},
    ptr::{addr_of, null_mut},
};
use windows_sys::Win32::{
    Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
        },
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetSecurityDescriptorControl,
        GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, SE_DACL_PROTECTED,
        SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, READ_CONTROL},
    System::{
        SystemServices::ACCESS_ALLOWED_ACE_TYPE,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

/// Owns the aligned buffer that holds the current user's SID.
struct UserSid(Vec<usize>);

impl UserSid {
    fn current() -> io::Result<Self> {
        let mut token = null_mut();
        // OpenProcessToken returns a new handle, which OwnedHandle closes.
        let token = unsafe {
            check(OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY,
                &mut token,
            ))?;
            OwnedHandle::from_raw_handle(token)
        };
        let mut size = 0;
        // The first call reports the required size. The second fills aligned storage.
        unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size) };
        if (size as usize) < size_of::<TOKEN_USER>() {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        unsafe {
            check(GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            ))?;
        }
        Ok(Self(buffer))
    }

    fn as_ptr(&self) -> PSID {
        // GetTokenInformation(TokenUser) initialized the header and the SID it points to.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}

/// Owns memory allocated by the Windows descriptor and SID conversion APIs.
struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // The originating API transfers ownership and specifies LocalFree.
        unsafe { LocalFree(self.0) };
    }
}

pub(super) fn create_private(path: &Path) -> io::Result<File> {
    let user = UserSid::current()?;
    let mut sid_text = null_mut();
    // The converter returns a NUL-terminated UTF-16 SID in LocalAlloc storage.
    let sid_text = unsafe {
        check(ConvertSidToStringSidW(user.as_ptr(), &mut sid_text))?;
        LocalMemory(sid_text.cast())
    };
    let sid = sid_text.0.cast::<u16>();
    // A successful conversion guarantees a terminator before the allocation ends.
    let sid_length = unsafe { (0..).take_while(|&i| *sid.add(i) != 0).count() };
    let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(sid, sid_length) });
    // Set the owner explicitly and protect the DACL from inherited grants.
    let sddl: Vec<_> = format!("O:{sid}D:P(A;;FA;;;{sid})")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut descriptor = null_mut();
    let descriptor = unsafe {
        check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ))?;
        LocalMemory(descriptor)
    };
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    // Resolve relative paths without asking the filesystem to inspect ancestors.
    let mut path: Vec<_> = absolute(path)?.as_os_str().encode_wide().collect();
    if path.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    path.push(0);
    // Create the file with the descriptor already in effect, without sharing the handle.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_WRITE | READ_CONTROL,
            0,
            &attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // A successful CreateFileW returns a new owned file handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

pub(super) fn is_owner_only(file: &File) -> io::Result<bool> {
    let user = UserSid::current()?;
    let mut owner = null_mut();
    let mut acl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // The owner and ACL pointers borrow the returned descriptor allocation.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let descriptor = LocalMemory(descriptor);
    if owner.is_null() || acl.is_null() {
        return Ok(false);
    }
    let mut control = 0;
    let mut revision = 0;
    // All descriptor, SID and ACL pointers come from successful Win32 calls.
    unsafe {
        check(GetSecurityDescriptorControl(
            descriptor.0,
            &mut control,
            &mut revision,
        ))?;
        if control & SE_DACL_PROTECTED == 0
            || EqualSid(owner, user.as_ptr()) == 0
            || (*acl).AceCount != 1
        {
            return Ok(false);
        }
        let mut entry = null_mut();
        check(GetAce(acl, 0, &mut entry))?;
        let header = &*entry.cast::<ACE_HEADER>();
        if u32::from(header.AceType) != ACCESS_ALLOWED_ACE_TYPE || header.AceFlags != 0 {
            return Ok(false);
        }
        let sid = addr_of!((*entry.cast::<ACCESS_ALLOWED_ACE>()).SidStart)
            .cast_mut()
            .cast();
        Ok(EqualSid(sid, owner) != 0)
    }
}

fn check(success: i32) -> io::Result<()> {
    if success == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
