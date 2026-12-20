// SPDX-License-Identifier: LicenseRef-Unknown
//! FilesWindow band-selection and path-title helpers.

use super::*;

pub fn band_selection(visible: &[(usize, Rect)], band: &BandState) -> BTreeSet<usize> {
    let x0 = band.from.0.min(band.to.0);
    let x1 = band.from.0.max(band.to.0);
    let y0 = band.from.1.min(band.to.1);
    let y1 = band.from.1.max(band.to.1);
    let mut selected = band.base.clone();
    for (index, rect) in visible {
        let intersects = rect.x < x1 && rect.x + rect.w > x0 && rect.y < y1 && rect.y + rect.h > y0;
        if intersects {
            selected.insert(*index);
        }
    }
    selected
}

pub fn path_title_or_path(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

