//! UE 5.7 package metadata section. Header-only package reads never visit this section.
use crate::archive::{NameRef, Reader, Span};
use crate::package::{Package, PackageError, PackageErrorKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PackageMetadata {
    pub root: BTreeMap<String, String>,
    pub objects: BTreeMap<String, BTreeMap<String, String>>,
}

fn malformed(offset: u64, message: impl Into<String>) -> PackageError {
    PackageError::new(
        PackageErrorKind::MalformedData,
        Some(offset),
        "Package.MetaData",
        message,
    )
}

impl Package {
    /// Loads optional saved package/object annotations, bounded to the next known section.
    pub fn read_metadata(&self, source: &[u8]) -> Result<Option<PackageMetadata>, PackageError> {
        let Some(offset) = self
            .summary
            .metadata_offset
            .map(|offset| offset.get())
            .filter(|offset| *offset != 0)
        else {
            return Ok(None);
        };
        let length = source.len() as u64;
        let mut end: Option<u64> = None;
        let mut consider = |candidate: u64| {
            if candidate > offset && candidate <= length {
                end = Some(end.map_or(candidate, |current| current.min(candidate)));
            }
        };
        for candidate in [
            length,
            u64::from(self.summary.total_header_size),
            self.summary.asset_registry_data_offset.get(),
            self.summary.bulk_data_start_offset,
            self.summary.thumbnail_table_offset.get(),
            self.summary.depends_offset.get(),
        ] {
            consider(candidate);
        }
        for export in &self.exports {
            consider(export.serial_offset.get());
        }
        for candidate in [
            self.summary.world_tile_info_data_offset,
            self.summary.payload_toc_offset,
            self.summary.data_resource_offset,
            self.summary.searchable_names_offset,
        ]
        .into_iter()
        .flatten()
        {
            consider(candidate.get());
        }
        let end = end.ok_or_else(|| malformed(offset, "metadata offset is outside the package"))?;
        let mut reader =
            Reader::new(source).bounded(Span::new(offset, end - offset)?, "Package.MetaData")?;
        let objects = reader.read_i32("Package.MetaData.ObjectCount")?;
        let root = reader.read_i32("Package.MetaData.RootCount")?;
        if objects < 0 || root < 0 {
            return Err(malformed(offset, "negative package metadata count"));
        }
        reader.checked_vec_capacity::<(String, BTreeMap<String, String>)>(
            objects as usize,
            8,
            "Package.MetaData.Objects",
        )?;
        reader.checked_vec_capacity::<(String, String)>(
            root as usize,
            12,
            "Package.MetaData.Root",
        )?;
        let mut result = PackageMetadata::default();
        for _ in 0..objects {
            // FSoftObjectPath is serialized by the package linker as a soft-path table index.
            let index = reader.read_i32("Package.MetaData.Object")?;
            let object = usize::try_from(index)
                .ok()
                .and_then(|index| self.soft_object_paths.get(index))
                .ok_or_else(|| {
                    malformed(reader.tell() - 4, "invalid metadata soft-object-path index")
                })?;
            let entry_count = reader.read_count("Package.MetaData.Count")?;
            reader.checked_vec_capacity::<(NameRef, String)>(
                entry_count,
                12,
                "Package.MetaData",
            )?;
            let mut values = BTreeMap::new();
            for entry_index in 0..entry_count {
                let name =
                    reader.read_name_ref(&format_args!("Package.MetaData[{entry_index}].Key"))?;
                let value =
                    reader.read_fstring(&format_args!("Package.MetaData[{entry_index}].Value"))?;
                let name = self
                    .resolve_name(name)
                    .ok_or_else(|| malformed(reader.tell(), "unresolved metadata name"))?;
                if values.insert(name, value).is_some() {
                    return Err(malformed(reader.tell(), "duplicate metadata key"));
                }
            }
            if result.objects.insert(object.clone(), values).is_some() {
                return Err(malformed(reader.tell(), "duplicate metadata object"));
            }
        }
        for _ in 0..root {
            let name = reader.read_name_ref("Package.MetaData.Name")?;
            let value = reader.read_fstring("Package.MetaData.Value")?;
            let name = self
                .resolve_name(name)
                .ok_or_else(|| malformed(reader.tell(), "unresolved root metadata name"))?;
            if result.root.insert(name, value).is_some() {
                return Err(malformed(reader.tell(), "duplicate root metadata key"));
            }
        }
        Ok(Some(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIXTURE: &[u8] = include_bytes!(
        "../../../fixtures/unreal-project/Content/Fixture/ParserNative/DA_Native.uasset"
    );
    #[test]
    fn metadata_is_optional_bounded_and_does_not_affect_header_reads() {
        let package = Package::parse(FIXTURE).unwrap();
        let offset = package.summary.metadata_offset.unwrap().get() as usize;
        let metadata = package.read_metadata(FIXTURE).unwrap().unwrap();
        assert_eq!(metadata.root["EmptyRoot"], "");
        assert_eq!(
            metadata.objects.values().next().unwrap()["Comment"],
            "café / 保存"
        );
        for (relative, value) in [
            (0, -1_i32),
            (4, -1),
            (0, i32::MAX),
            (8, i32::MAX),
            (12, -1),
            (16, i32::MAX),
        ] {
            let mut malformed = FIXTURE.to_vec();
            malformed[offset + relative..offset + relative + 4]
                .copy_from_slice(&value.to_le_bytes());
            let header = Package::parse(&malformed)
                .expect("metadata does not participate in header parsing");
            assert!(
                header.read_metadata(&malformed).is_err(),
                "metadata mutation at {relative}"
            );
        }
        for end in offset..offset + 24 {
            assert!(package.read_metadata(&FIXTURE[..end]).is_err());
        }
        let mut no_metadata = package.clone();
        no_metadata.summary.metadata_offset = None;
        assert_eq!(no_metadata.read_metadata(FIXTURE).unwrap(), None);
        assert!(
            Package::parse_header(
                &FIXTURE[..package.summary.total_header_size as usize],
                FIXTURE.len()
            )
            .is_ok()
        );
    }
}
