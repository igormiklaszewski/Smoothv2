//! An app's jump list, as the Windows taskbar shows it on right-click: pinned items, the app's
//! own categories, its recent or frequent items and its tasks.
//!
//! Taken from Muelle (https://github.com/crafter-station/Muelle), MIT licence, see
//! `LICENSE-MUELLE`; cut down to what Smooth needs.
//!
//! Windows does not document these interfaces. If a build changes them, they are not found and
//! the list is empty: the menu then has its own items only.

// The interfaces keep the method names Windows gives them.
#![allow(non_snake_case)]

use std::{ffi::c_void, path::Path, sync::mpsc, time::Duration};

use windows::{
    core::{w, IUnknown, IUnknown_Vtbl, Interface, BOOL, GUID, HRESULT, HSTRING, PCSTR, PCWSTR, PWSTR},
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, E_OUTOFMEMORY, HWND, PROPERTYKEY},
        Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_AppUserModel_IsDestListSeparator, PKEY_Link_Arguments, PKEY_Title},
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistStream, IStream, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
        },
        UI::{
            Shell::{
                BHID_SFUIObject,
                Common::{IObjectArray, ITEMIDLIST},
                DestinationList, FOLDERID_AppsFolder, IContextMenu, ILGetSize, IShellItem, IShellItem2, IShellLinkW,
                PropertiesSystem::IPropertyStore,
                SHCreateItemInKnownFolder, SHCreateMemStream, SHGetIDListFromObject, SHGetNameFromIDList, SHGetPathFromIDListW, SHLoadIndirectString, ShellExecuteExW, ShellLink, CMF_DEFAULTONLY,
                CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, KF_FLAG_DEFAULT, SEE_MASK_FLAG_LOG_USAGE, SEE_MASK_IDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SIGDN, SIGDN_DESKTOPABSOLUTEPARSING,
                SIGDN_NORMALDISPLAY,
            },
            WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, GetMenuDefaultItem, GET_MENU_DEFAULT_ITEM_FLAGS, SW_SHOWNORMAL},
        },
    },
};

/// Recent, frequent and the app's own items together, as the taskbar shows by default.
const MAX_ITEMS: usize = 10;
/// The longest label kept.
const MAX_LABEL: usize = 260;

const CLSID_APPLICATION_RESOLVER: GUID = GUID::from_u128(0x660b90c8_73a9_4b58_8cae_355b7f55341b);
const CLSID_AUTOMATIC_DESTINATION_LIST: GUID = GUID::from_u128(0xf0ae1542_f497_484b_a175_a20db09144ba);
/// The destination list's reading interface changed IID within Windows 10
/// (10240, then 10547) but kept its layout.
const IID_DESTINATION_LISTS: [GUID; 2] = [GUID::from_u128(0x507101cd_f6ad_46c8_8e20_eeb9e6bac47f), GUID::from_u128(0xfebd543d_1f7b_4b38_940b_5933bd2cb21b)];

const PKEY_APP_USER_MODEL_HOST_ENVIRONMENT: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 14 };
const PKEY_APP_USER_MODEL_ACTIVATION_CONTEXT: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 20 };
const CMIC_MASK_NOASYNC: u32 = 0x0000_0100;
const CMIC_MASK_UNICODE: u32 = 0x0000_4000;
const CMIC_MASK_FLAG_LOG_USAGE: u32 = 0x0400_0000;

#[windows_core::interface("de25675a-72de-44b4-9373-05170450c140")]
unsafe trait IApplicationResolver: IUnknown {
    fn GetAppIDForShortcut(&self, item: *mut c_void, app_id: *mut PWSTR) -> HRESULT;
    fn GetAppIDForShortcutObject(&self, link: *mut c_void, item: *mut c_void, app_id: *mut PWSTR) -> HRESULT;
    fn GetAppIDForWindow(&self, hwnd: HWND, app_id: *mut PWSTR, pinning_prevented: *mut BOOL, explicit: *mut BOOL, embedded_shortcut_valid: *mut BOOL) -> HRESULT;
}

#[windows_core::interface("e9c5ef8d-fd41-4f72-ba87-eb03bad5817c")]
unsafe trait IAutomaticDestinationList: IUnknown {
    fn Initialize(&self, app_id: PCWSTR, link: PCWSTR, reserved: PCWSTR) -> HRESULT;
    fn HasList(&self, has: *mut BOOL) -> HRESULT;
    fn GetList(&self, kind: i32, max: u32, flags: u32, iid: *const GUID, object: *mut *mut c_void) -> HRESULT;
}

/// The IID is the first of [`IID_DESTINATION_LISTS`]; the object
/// is queried for each.
#[windows_core::interface("507101cd-f6ad-46c8-8e20-eeb9e6bac47f")]
unsafe trait IDestinationList: IUnknown {
    fn SetMinItems(&self) -> HRESULT;
    fn SetApplicationID(&self, app_id: PCWSTR) -> HRESULT;
    fn GetSlotCount(&self) -> HRESULT;
    fn GetCategoryCount(&self, count: *mut u32) -> HRESULT;
    fn GetCategory(&self, index: u32, flags: i32, category: *mut Category) -> HRESULT;
    fn DeleteCategory(&self) -> HRESULT;
    fn EnumerateCategoryDestinations(&self, index: u32, iid: *const GUID, object: *mut *mut c_void) -> HRESULT;
}

#[repr(C)]
#[derive(Default)]
struct Category {
    kind: i32,
    /// A union: the name of an app's own category (`CATEGORY_CUSTOM`), or
    /// which known category it is (`CATEGORY_KNOWN`).
    name_or_known: usize,
    count: i32,
    reserved: [i32; 10],
}

const CATEGORY_CUSTOM: i32 = 0;
const CATEGORY_KNOWN: i32 = 1;
const CATEGORY_TASKS: i32 = 2;
const KNOWN_FREQUENT: i32 = 1;
const KNOWN_RECENT: i32 = 2;
const LIST_PINNED: i32 = 0;
const LIST_RECENT: i32 = 1;
const LIST_FREQUENT: i32 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Section {
    Pinned,
    Frequent,
    Recent,
    Tasks,
    /// A category the app names itself, such as a browser's "Most visited".
    Custom(String),
}

#[derive(Debug, Clone)]
pub struct Group {
    pub section: Section,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone)]
pub enum Entry {
    Item {
        label: String,
        target: Target,
    },
    /// Between an app's tasks.
    Separator,
}

/// What a jump list entry opens, in a form that can be sent to the
/// process that opens it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A file or folder, by its shell ID list.
    Item { id_list: Vec<u8> },
    /// A shortcut as it saves itself to a stream: the app's tasks and most of
    /// its own categories.
    Link { stream: Vec<u8> },
}

/// The jump list of app `id`, whose open windows are `windows`. Reading happens on a thread of
/// its own: a recent file on a share that is gone must not hold up the interface.
#[must_use]
pub fn of(id: &str, windows: &[isize]) -> Vec<Group> {
    let (tx, rx) = mpsc::channel();
    let (id, windows) = (id.to_owned(), windows.to_vec());
    crate::util::thread("jump list", move || with_com(|| drop(tx.send(find(&id, &windows)))));
    rx.recv_timeout(Duration::from_millis(250)).unwrap_or_default()
}

fn with_com(f: impl FnOnce()) {
    // SAFETY: Balanced with the call below, on this thread.
    let ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    f();
    if ok {
        unsafe { CoUninitialize() };
    }
}

/// The list filed under the app's own name, or else under that of one of its windows.
fn find(id: &str, windows: &[isize]) -> Vec<Group> {
    let groups = read(id);
    if !groups.is_empty() {
        return groups;
    }
    windows.iter().take(8).filter_map(|w| window_app_id(*w)).map(|app| read(&app)).find(|g| !g.is_empty()).unwrap_or_default()
}

fn window_app_id(hwnd: isize) -> Option<String> {
    // SAFETY: The resolver lives through the call, and the string is freed once read.
    unsafe {
        let resolver: IApplicationResolver = CoCreateInstance::<_, IUnknown>(&CLSID_APPLICATION_RESOLVER, None, CLSCTX_INPROC_SERVER).ok()?.cast().ok()?;
        let mut app_id = PWSTR::null();
        let (mut a, mut b, mut c) = (BOOL::default(), BOOL::default(), BOOL::default());
        resolver.GetAppIDForWindow(HWND(hwnd as *mut _), &mut app_id, &mut a, &mut b, &mut c).ok().ok()?;
        take_string(app_id)
    }
}

/// The jump list of the app filed as `app_id`, in the taskbar's order:
/// pinned items, the app's categories (its own, recent, frequent), then its
/// tasks. Empty groups are left out.
#[must_use]
pub fn read(app_id: &str) -> Vec<Group> {
    let app_id = HSTRING::from(app_id);
    let automatic = automatic_list(&app_id);
    let custom = custom_list(&app_id);
    let mut groups = Vec::new();
    let mut seen = Vec::new();

    let pinned = automatic.as_ref().and_then(|list| automatic_entries(list, LIST_PINNED)).unwrap_or_default();
    for (key, _) in &pinned {
        seen.push(key.clone());
    }
    push_group(&mut groups, Section::Pinned, pinned, usize::MAX, &mut Vec::new());

    let mut room = MAX_ITEMS;
    let mut tasks = None;
    let count = custom.as_ref().map_or(0, |list| {
        let mut count = 0;
        // SAFETY: `count` outlives the call.
        unsafe { list.GetCategoryCount(&mut count) }.ok().map_or(0, |()| count)
    });
    for index in 0..count {
        let Some(list) = &custom else { break };
        let mut category = Category::default();
        // SAFETY: `category` has the layout the list fills in.
        if unsafe { list.GetCategory(index, 1, &mut category) }.is_err() {
            continue;
        }
        match category.kind {
            CATEGORY_CUSTOM => {
                // SAFETY: For an app's own category the union holds its name,
                // allocated for the caller.
                let name = unsafe { take_string(PWSTR(category.name_or_known as *mut u16)) };
                let Some(name) = name.map(|name| indirect(&name)) else {
                    continue;
                };
                let entries = destinations(list, index).unwrap_or_default();
                push_group(&mut groups, Section::Custom(name), entries, room, &mut seen);
            }
            CATEGORY_KNOWN => {
                let (section, kind) = match category.name_or_known as u32 as i32 {
                    KNOWN_FREQUENT => (Section::Frequent, LIST_FREQUENT),
                    KNOWN_RECENT => (Section::Recent, LIST_RECENT),
                    _ => continue,
                };
                let entries = automatic.as_ref().and_then(|list| automatic_entries(list, kind)).unwrap_or_default();
                push_group(&mut groups, section, entries, room, &mut seen);
            }
            CATEGORY_TASKS if tasks.is_none() => tasks = Some(index),
            _ => {}
        }
        room = MAX_ITEMS.saturating_sub(shown(&groups));
    }
    // Without a list of its own, an app gets its recent items.
    if count == 0 {
        let entries = automatic.as_ref().and_then(|list| automatic_entries(list, LIST_RECENT)).unwrap_or_default();
        push_group(&mut groups, Section::Recent, entries, room, &mut seen);
    }
    if let (Some(list), Some(index)) = (&custom, tasks) {
        let entries = destinations(list, index).unwrap_or_default();
        push_group(&mut groups, Section::Tasks, entries, usize::MAX, &mut Vec::new());
    }
    groups
}

/// Opens a jump list entry. A file goes to `program`, the app whose list it is, as on the taskbar.
pub fn open(target: &Target, program: Option<&str>) {
    crate::util::earn_foreground();
    let (target, program) = (target.clone(), program.map(str::to_owned));
    crate::util::thread("jump open", move || {
        with_com(|| {
            let _ = match &target {
                Target::Item { id_list } => open_item(id_list, program.as_deref()),
                Target::Link { stream } => open_link(stream),
            };
        })
    });
}

fn shown(groups: &[Group]) -> usize {
    groups.iter().filter(|group| !matches!(group.section, Section::Pinned | Section::Tasks)).map(|group| group.entries.len()).sum()
}

/// Adds the entries not already shown (an item pinned also stays in the
/// recent list), up to `room`, and the group only if any remain.
fn push_group(groups: &mut Vec<Group>, section: Section, entries: Vec<(String, Entry)>, room: usize, seen: &mut Vec<String>) {
    let mut kept = Vec::new();
    for (key, entry) in entries {
        if kept.len() >= room {
            break;
        }
        if !key.is_empty() && seen.contains(&key) {
            continue;
        }
        if !key.is_empty() {
            seen.push(key);
        }
        kept.push(entry);
    }
    // A separator never starts, ends or doubles in a list.
    let mut entries: Vec<Entry> = Vec::with_capacity(kept.len());
    for entry in kept {
        let after_separator = entries.last().is_none_or(|last| matches!(last, Entry::Separator));
        if matches!(entry, Entry::Separator) && after_separator {
            continue;
        }
        entries.push(entry);
    }
    if matches!(entries.last(), Some(Entry::Separator)) {
        entries.pop();
    }
    if !entries.is_empty() {
        groups.push(Group { section, entries });
    }
}

fn automatic_list(app_id: &HSTRING) -> Option<IAutomaticDestinationList> {
    // SAFETY: `app_id` lives through the call.
    unsafe {
        let list: IAutomaticDestinationList = CoCreateInstance::<_, IUnknown>(&CLSID_AUTOMATIC_DESTINATION_LIST, None, CLSCTX_INPROC_SERVER).ok()?.cast().ok()?;
        list.Initialize(PCWSTR(app_id.as_ptr()), PCWSTR::null(), PCWSTR::null()).ok().ok()?;
        Some(list)
    }
}

fn custom_list(app_id: &HSTRING) -> Option<IDestinationList> {
    // SAFETY: Each interface pointer queried is owned by the wrapper it is
    // turned into; `app_id` lives through the call.
    unsafe {
        let object: IUnknown = CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER).ok()?;
        let list = IID_DESTINATION_LISTS.iter().find_map(|iid| {
            let mut raw = std::ptr::null_mut();
            object.query(iid, &mut raw).is_ok().then(|| IDestinationList::from_raw(raw))
        })?;
        list.SetApplicationID(PCWSTR(app_id.as_ptr())).ok().ok()?;
        Some(list)
    }
}

fn automatic_entries(list: &IAutomaticDestinationList, kind: i32) -> Option<Vec<(String, Entry)>> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: The returned pointer is an `IObjectArray`, owned from here.
    unsafe {
        list.GetList(kind, MAX_ITEMS as u32 * 2, 1, &IObjectArray::IID, &mut raw).ok().ok()?;
        Some(entries(&IObjectArray::from_raw(raw), false))
    }
}

fn destinations(list: &IDestinationList, index: u32) -> Option<Vec<(String, Entry)>> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: The returned pointer is an `IObjectArray`, owned from here.
    unsafe {
        list.EnumerateCategoryDestinations(index, &IObjectArray::IID, &mut raw).ok().ok()?;
        let array = IObjectArray::from_raw(raw);
        let category_is_tasks = {
            let mut category = Category::default();
            list.GetCategory(index, 1, &mut category).is_ok() && category.kind == CATEGORY_TASKS
        };
        Some(entries(&array, category_is_tasks))
    }
}

/// Each entry with the key that tells whether it is already shown.
fn entries(array: &IObjectArray, tasks: bool) -> Vec<(String, Entry)> {
    // SAFETY: Reads the array's own count.
    let count = unsafe { array.GetCount() }.unwrap_or(0);
    (0..count)
        // SAFETY: Each index is below the count the array reports.
        .filter_map(|index| unsafe { array.GetAt::<IUnknown>(index) }.ok())
        .filter_map(|object| entry(&object, tasks))
        .collect()
}

fn entry(object: &IUnknown, tasks: bool) -> Option<(String, Entry)> {
    if let Ok(item) = object.cast::<IShellItem>() {
        // SAFETY: Each returned string and ID list is freed once copied.
        unsafe {
            let label = take_string(item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?)?;
            let key = item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING).ok().and_then(|name| take_string(name)).unwrap_or_default().to_uppercase();
            let id_list = copy_id_list(SHGetIDListFromObject(&item).ok()?)?;
            return Some((key, Entry::Item { label: shorten(&label), target: Target::Item { id_list } }));
        }
    }
    let link = object.cast::<IShellLinkW>().ok()?;
    let store = link.cast::<IPropertyStore>().ok();
    if tasks && store.as_ref().is_some_and(|store| property(store, &PKEY_AppUserModel_IsDestListSeparator) == "true") {
        return Some((String::new(), Entry::Separator));
    }
    let title = store.as_ref().map(|store| property(store, &PKEY_Title)).filter(|title| !title.is_empty()).map(|title| indirect(&title));
    // SAFETY: The ID list is freed after its names are read.
    let (name, path) = unsafe {
        match link.GetIDList() {
            Ok(id_list) if !id_list.is_null() => {
                let name = |kind: SIGDN| SHGetNameFromIDList(id_list, kind).ok().and_then(|name| take_string(name));
                let names = (name(SIGDN_NORMALDISPLAY), name(SIGDN_DESKTOPABSOLUTEPARSING));
                CoTaskMemFree(Some(id_list as *const c_void));
                names
            }
            _ => (None, None),
        }
    };
    let label = title.or(name).filter(|label| !label.is_empty())?;
    let arguments = store.as_ref().map(|store| property(store, &PKEY_Link_Arguments)).unwrap_or_default();
    let key = format!("{}\u{0}{arguments}", path.as_deref().unwrap_or_default()).to_uppercase();
    let stream = save_link(&link)?;
    Some((key, Entry::Item { label: shorten(&label), target: Target::Link { stream } }))
}

fn save_link(link: &IShellLinkW) -> Option<Vec<u8>> {
    // SAFETY: The buffer has the length the stream reports and is read into
    // only up to it.
    unsafe {
        let persist: IPersistStream = link.cast().ok()?;
        let stream: IStream = SHCreateMemStream(None)?;
        persist.Save(&stream, true).ok()?;
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME).ok()?;
        let length = u32::try_from(stat.cbSize).ok()?;
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut bytes = vec![0u8; length as usize];
        let mut read = 0;
        stream.Read(bytes.as_mut_ptr().cast(), length, Some(&mut read)).ok().ok()?;
        bytes.truncate(read as usize);
        Some(bytes)
    }
}

fn load_link(stream: &[u8]) -> windows::core::Result<IShellLinkW> {
    // SAFETY: The stream is a copy of `stream`, alive through the load.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let memory = SHCreateMemStream(Some(stream)).ok_or_else(|| windows::core::Error::from_hresult(E_OUTOFMEMORY))?;
        link.cast::<IPersistStream>()?.Load(&memory)?;
        Ok(link)
    }
}

/// Copies and frees an ID list the shell allocated.
///
/// # Safety
/// `id_list` must be null or a valid ID list allocated with `CoTaskMemAlloc`.
unsafe fn copy_id_list(id_list: *mut ITEMIDLIST) -> Option<Vec<u8>> {
    if id_list.is_null() {
        return None;
    }
    // SAFETY: `ILGetSize` gives the size of the whole list, terminator included.
    unsafe {
        let size = ILGetSize(Some(id_list)) as usize;
        let bytes = std::slice::from_raw_parts(id_list.cast::<u8>(), size).to_vec();
        CoTaskMemFree(Some(id_list as *const c_void));
        is_id_list(&bytes).then_some(bytes)
    }
}

/// `true` when `bytes` is a whole ID list: items whose sizes stay inside it,
/// then the two-byte zero that ends it. Checked before the shell reads an ID
/// list received from another process.
fn is_id_list(bytes: &[u8]) -> bool {
    let mut offset = 0usize;
    loop {
        let Some(size) = bytes.get(offset..offset + 2).map(|size| usize::from(u16::from_le_bytes([size[0], size[1]]))) else {
            return false;
        };
        if size == 0 {
            return offset + 2 == bytes.len();
        }
        if size < 2 {
            return false;
        }
        offset += size;
    }
}

fn open_item(id_list: &[u8], program: Option<&str>) -> windows::core::Result<()> {
    if !is_id_list(id_list) {
        return Err(windows::core::Error::from_hresult(E_INVALIDARG));
    }
    let pointer = id_list.as_ptr().cast::<ITEMIDLIST>();
    let mut path = [0u16; 260];
    // SAFETY: `id_list` is a whole ID list (checked above).
    let file = unsafe { SHGetPathFromIDListW(pointer, &mut path) }
        .as_bool()
        .then(|| {
            let len = path.iter().position(|&unit| unit == 0).unwrap_or(path.len());
            String::from_utf16_lossy(&path[..len])
        })
        .filter(|file| Path::new(file).is_file());
    let program = program.filter(|p| p.to_lowercase().ends_with(".exe") && Path::new(p).is_file());
    let (file_name, parameters) = match (program, file) {
        // A path of Windows cannot hold a quotation mark.
        (Some(program), Some(file)) => (Some(HSTRING::from(program)), Some(HSTRING::from(format!("\"{file}\"")))),
        _ => (None, None),
    };
    let mut request =
        SHELLEXECUTEINFOW { cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_LOG_USAGE, lpVerb: w!("open"), nShow: SW_SHOWNORMAL.0, ..Default::default() };
    // The program opening the item starts in its own folder, not in ours.
    let directory = program.and_then(|p| Path::new(p).parent()).map(|p| HSTRING::from(p.as_os_str()));
    if let (Some(file_name), Some(parameters)) = (&file_name, &parameters) {
        request.lpFile = PCWSTR(file_name.as_ptr());
        request.lpParameters = PCWSTR(parameters.as_ptr());
        if let Some(directory) = &directory {
            request.lpDirectory = PCWSTR(directory.as_ptr());
        }
    } else {
        request.fMask |= SEE_MASK_IDLIST;
        request.lpVerb = PCWSTR::null();
        request.lpIDList = pointer.cast_mut().cast();
    }
    // SAFETY: The strings and the ID list live through the call.
    unsafe { ShellExecuteExW(&mut request) }
}

/// A shortcut opens through its default command, as the taskbar does; a
/// Store app's task, through the app with the task's activation context.
fn open_link(stream: &[u8]) -> windows::core::Result<()> {
    let link = load_link(stream)?;
    let mut menu: IContextMenu = link.cast()?;
    let mut parameters = String::new();
    if let Ok(store) = link.cast::<IPropertyStore>() {
        let app_id = property(&store, &PKEY_AppUserModel_ID);
        if !app_id.is_empty() {
            // SAFETY: Only resolves and queries the app's own shell item.
            let packaged = unsafe { SHCreateItemInKnownFolder::<_, IShellItem2>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, &HSTRING::from(app_id)) }.ok().filter(|app| {
                // SAFETY: Reads a number property of the item.
                unsafe { app.GetUInt32(&PKEY_APP_USER_MODEL_HOST_ENVIRONMENT) }.is_ok_and(|host| host != 0)
            });
            if let Some(app) = packaged {
                // SAFETY: Binds to the item's own context menu.
                let app_menu = unsafe { app.BindToHandler::<_, IContextMenu>(None, &BHID_SFUIObject) };
                if let Ok(app_menu) = app_menu {
                    menu = app_menu;
                    parameters = property(&store, &PKEY_APP_USER_MODEL_ACTIVATION_CONTEXT);
                }
            }
        }
    }
    invoke_default(&menu, &parameters)
}

fn invoke_default(menu: &IContextMenu, parameters: &str) -> windows::core::Result<()> {
    // SAFETY: The popup menu is destroyed before returning; the strings live
    // through the call.
    unsafe {
        let popup = CreatePopupMenu()?;
        let result = (|| {
            menu.QueryContextMenu(popup, 0, 1, 0x7FFF, CMF_DEFAULTONLY).ok()?;
            let id = GetMenuDefaultItem(popup, 0, GET_MENU_DEFAULT_ITEM_FLAGS(0));
            if id == u32::MAX || id == 0 {
                return Err(windows::core::Error::from_hresult(E_FAIL));
            }
            let verb = (id - 1) as usize;
            let parameters = HSTRING::from(parameters);
            let request = CMINVOKECOMMANDINFOEX {
                cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: CMIC_MASK_UNICODE | CMIC_MASK_NOASYNC | CMIC_MASK_FLAG_LOG_USAGE,
                lpVerb: PCSTR(verb as *const u8),
                lpVerbW: PCWSTR(verb as *const u16),
                lpParametersW: if parameters.is_empty() { PCWSTR::null() } else { PCWSTR(parameters.as_ptr()) },
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            menu.InvokeCommand((&raw const request).cast::<CMINVOKECOMMANDINFO>())
        })();
        let _ = DestroyMenu(popup);
        result
    }
}

fn property(store: &IPropertyStore, key: &PROPERTYKEY) -> String {
    // SAFETY: Reads a property into an owned value.
    unsafe { store.GetValue(key) }.map_or_else(|_| String::new(), |value| value.to_string())
}

/// Resolves `@dll,-id` and `ms-resource:` labels.
fn indirect(text: &str) -> String {
    if !text.starts_with('@') {
        return text.to_owned();
    }
    let mut buffer = [0u16; 512];
    // SAFETY: Writes into a bounded buffer.
    if unsafe { SHLoadIndirectString(&HSTRING::from(text), &mut buffer, None) }.is_ok() {
        let len = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
        if len > 0 {
            return String::from_utf16_lossy(&buffer[..len]);
        }
    }
    text.to_owned()
}

fn shorten(label: &str) -> String {
    label.chars().take(MAX_LABEL).collect()
}

/// Reads and frees a string the shell allocated.
///
/// # Safety
/// `text` must be null or a string allocated with `CoTaskMemAlloc`.
unsafe fn take_string(text: PWSTR) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: Guaranteed by the caller.
    unsafe {
        let value = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const c_void));
        value.filter(|value| !value.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_lists_must_end_inside_their_bytes() {
        assert!(is_id_list(&[0, 0]));
        assert!(is_id_list(&[4, 0, 7, 7, 0, 0]));
        assert!(!is_id_list(&[]));
        assert!(!is_id_list(&[4, 0, 7, 7]));
        assert!(!is_id_list(&[9, 0, 7, 7, 0, 0]));
        assert!(!is_id_list(&[1, 0, 0, 0]));
        assert!(!is_id_list(&[0, 0, 0]));
    }

    #[test]
    fn separators_never_start_end_or_double_a_group() {
        let item = |label: &str| (label.to_owned(), Entry::Item { label: label.to_owned(), target: Target::Item { id_list: vec![0, 0] } });
        let separator = || (String::new(), Entry::Separator);
        let mut groups = Vec::new();
        push_group(&mut groups, Section::Tasks, vec![separator(), item("A"), separator(), separator(), item("B"), separator()], usize::MAX, &mut Vec::new());
        let shape: Vec<bool> = groups[0].entries.iter().map(|entry| matches!(entry, Entry::Separator)).collect();
        assert_eq!(shape, [false, true, false]);
    }

    #[test]
    fn items_already_shown_and_beyond_the_room_are_left_out() {
        let item = |key: &str| (key.to_owned(), Entry::Item { label: key.to_owned(), target: Target::Item { id_list: vec![0, 0] } });
        let mut groups = Vec::new();
        let mut seen = vec!["PINNED".to_owned()];
        push_group(&mut groups, Section::Recent, vec![item("PINNED"), item("A"), item("B"), item("C")], 2, &mut seen);
        push_group(&mut groups, Section::Frequent, vec![item("PINNED")], 5, &mut seen);
        assert_eq!(groups.len(), 1);
        let labels: Vec<&str> = groups[0]
            .entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Item { label, .. } => Some(label.as_str()),
                Entry::Separator => None,
            })
            .collect();
        assert_eq!(labels, ["A", "B"]);
    }
}
