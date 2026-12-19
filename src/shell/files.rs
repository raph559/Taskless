//! Show files and folders only in Start search results. Query the
//! Windows search index via its OLE DB provider (Search.CollatorDSO)
//! on a worker thread. Querying the index directly avoids the cost of
//! creating a WinRT StorageItem for every matching file.

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Search::*;
use windows::core::*;

/// A file or folder found.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundFile {
    pub name: String,
    pub path: String,
    /// The folder it is in, shown under its name.
    pub folder: String,
    pub dir: bool,
}

/// Where nobody looks for a file of theirs: build output, packages, app
/// data, hidden folders (a name starting with a dot: .git, .venv...).
fn hidden_place(path: &str) -> bool {
    let p = path.to_lowercase().replace('/', "\\");
    let parts: Vec<&str> = p.split('\\').collect();
    parts.iter().any(|part| {
        part.starts_with('.')
            || ["target", "node_modules", "appdata", "$recycle.bin", "obj", "__pycache__", "site-packages", "steamapps"]
                .contains(part)
    }) || p.contains("\\go\\pkg\\")
}

/// Up to `max` files and folders of the user's whose names match `query`
/// (as the Start panel matches apps: starting with it first), from the
/// index; none if the index cannot be asked.
pub fn search(query: &str, max: usize) -> Vec<FoundFile> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    match ask_index(query) {
        Ok(mut found) => {
            found.retain(|f| !hidden_place(&f.path));
            let mut ranked: Vec<(u8, usize, FoundFile)> = found
                .into_iter()
                .enumerate()
                .filter_map(|(i, f)| crate::start::rank(&f.name, query).map(|r| (r, i, f)))
                .collect();
            ranked.sort_by_key(|(r, i, _)| (*r, *i));
            ranked.into_iter().take(max).map(|(_, _, f)| f).collect()
        }
        Err(e) => {
            crate::log!("start: no file search ({e})");
            Vec::new()
        }
    }
}

/// The OLE DB command dialect GUID (DBGUID_DEFAULT).
const DBGUID_DEFAULT: GUID = GUID::from_u128(0xc8b521fb_5cf3_11ce_ade5_00aa0044773d);
/// A path's room in a row, in UTF-16 units.
const PATH_UNITS: usize = 1024;

/// What a query string may not hold in SQL: quotes doubled, wildcards
/// out.
fn sql_text(q: &str) -> String {
    q.replace('\'', "''").replace(['%', '_', '[', ']', '"', '*'], "")
}

/// The index's files and folders under the user's folder with a word of
/// their name starting with `query`, the most recently changed first.
fn ask_index(query: &str) -> Result<Vec<FoundFile>> {
    let home = std::env::var("USERPROFILE").map_err(|_| Error::from(E_FAIL))?;
    let mut sql = format!(
        // A word of the name starting with it: the index's own word list,
        // where LIKE '%...%' read every name (a second for a common word).
        "SELECT TOP 150 System.ItemPathDisplay FROM SystemIndex WHERE SCOPE='file:{}' \
         AND CONTAINS(System.FileName, '\"{}*\"')",
        home.replace('\\', "/"),
        sql_text(query)
    );
    // Build output and the like go after (hidden_place): left out by the
    // index itself (NOT LIKE on the path), they cost half a second.
    sql.push_str(" ORDER BY System.DateModified DESC");
    let paths = unsafe { run(&sql)? };
    Ok(paths
        .into_iter()
        .map(|path| {
            let p = std::path::Path::new(&path);
            FoundFile {
                name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                folder: p.parent().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
                dir: p.is_dir(),
                path,
            }
        })
        .collect())
}

/// Runs `sql` on the index: its first column of every row, as text.
unsafe fn run(sql: &str) -> Result<Vec<String>> {
    unsafe {
        let clsid = CLSIDFromProgID(w!("Search.CollatorDSO"))?;
        let source: IDBInitialize = CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER)?;
        source.Initialize()?;
        let session = source.cast::<IDBCreateSession>()?.CreateSession(None, &IDBCreateCommand::IID)?;
        let command = session.cast::<IDBCreateCommand>()?.CreateCommand(None, &ICommandText::IID)?;
        let text: ICommandText = command.cast()?;
        text.SetCommandText(&DBGUID_DEFAULT, &HSTRING::from(sql))?;
        let mut rows: Option<IUnknown> = None;
        text.cast::<ICommand>()?.Execute(None, &IRowset::IID, None, None, Some(&mut rows))?;
        let rowset: IRowset = rows.ok_or_else(|| Error::from(E_FAIL))?.cast()?;

        // One column read as text: its status, length (bytes), value.
        #[repr(C)]
        struct Row {
            status: u32,
            length: usize,
            value: [u16; PATH_UNITS],
        }
        let binding = DBBINDING {
            iOrdinal: 1,
            obValue: std::mem::offset_of!(Row, value),
            obLength: std::mem::offset_of!(Row, length),
            obStatus: std::mem::offset_of!(Row, status),
            dwPart: (DBPART_VALUE.0 | DBPART_LENGTH.0 | DBPART_STATUS.0) as u32,
            dwMemOwner: DBMEMOWNER_CLIENTOWNED.0 as u32,
            eParamIO: DBPARAMIO_NOTPARAM.0 as u32,
            cbMaxLen: PATH_UNITS * 2,
            wType: DBTYPE_WSTR.0 as u16,
            ..Default::default()
        };
        let accessor: IAccessor = rowset.cast()?;
        let mut handle = HACCESSOR(0);
        accessor.CreateAccessor(DBACCESSOR_ROWDATA.0 as u32, 1, &binding, size_of::<Row>(), &mut handle, None)?;

        let mut out = Vec::new();
        let mut handles = [0usize; 16];
        loop {
            let mut got = 0usize;
            let mut array = handles.as_mut_ptr();
            let hr = (Interface::vtable(&rowset).GetNextRows)(
                rowset.as_raw(),
                0,
                0,
                handles.len() as isize,
                &mut got,
                &mut array,
            );
            if hr.is_err() || got == 0 {
                break;
            }
            for &h in &handles[..got] {
                let mut row = Row { status: 1, length: 0, value: [0; PATH_UNITS] };
                if rowset.GetData(h, handle, (&mut row as *mut Row).cast()).is_ok() && row.status == DBSTATUS_S_OK.0 as u32 {
                    let units = (row.length / 2).min(PATH_UNITS);
                    out.push(String::from_utf16_lossy(&row.value[..units]));
                }
            }
            let _ = rowset.ReleaseRows(got, handles.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut());
            if hr != S_OK {
                // DB_S_ENDOFROWSET: the last ones came.
                break;
            }
        }
        let _ = accessor.ReleaseAccessor(handle, None);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_output_and_app_data_are_left_out() {
        assert!(hidden_place(r"C:\Users\me\prog\x\target\debug\x.d"));
        assert!(hidden_place(r"C:\Users\me\AppData\Local\x.txt"));
        assert!(hidden_place(r"C:\Users\me\.config"));
        assert!(!hidden_place(r"C:\Users\me\Documents\Rapport.docx"));
    }

    #[test]
    fn typed_text_cannot_break_the_sql() {
        assert_eq!(sql_text("l'été \"50%_[x]*"), "l''été 50x");
    }
}
