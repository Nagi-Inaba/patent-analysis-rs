use std::ffi::OsStr;

use crate::{
    InspectError,
    dataset::{Dataset, read_snapshot},
};

pub fn read(source: &OsStr, root: &OsStr) -> Result<Dataset, InspectError> {
    if crate::dataset::is_json(source) {
        crate::dataset::read_v2(source, root)
    } else {
        read_snapshot(source, root, None)
    }
}
