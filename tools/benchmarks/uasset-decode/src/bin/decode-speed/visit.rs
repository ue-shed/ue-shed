//! What the speed tool and the library in `probe.rs` do with a package. The walk over the results is
//! the dump's.

use uasset_parser::asset::{
    AssetDecodeContext, AssetDecodeSession, AssetError, DecodedAsset, PropertyDecodeFilter,
};
use uasset_parser::gatherable_text::read_gatherable_text;
use uasset_parser::package::PackageError;
use uasset_parser::schema::embedded_source_model;
use uasset_parser::{HeaderIndex, Package};

use crate::canon::{Canon, Encode};

type Decoded = Result<Option<DecodedAsset>, AssetError>;

pub fn decode(
    source: &[u8],
    package: &Package,
    filter: Option<&dyn PropertyDecodeFilter>,
    mut each: impl FnMut(Decoded),
) {
    let context = AssetDecodeContext {
        source,
        package,
        schemas: embedded_source_model(),
        property_filter: filter,
    };
    let mut session = AssetDecodeSession::new(&context);
    for export in &package.exports {
        each(session.decode(export));
    }
}

pub fn visit(canon: &mut Canon<'_>, decoded: &Decoded) {
    canon.array(|canon| match decoded {
        Ok(Some(asset)) => {
            canon.string("decoded");
            asset.encode(canon);
        }
        Ok(None) => canon.string("skipped"),
        Err(error) => {
            canon.string("error");
            error.encode(canon);
        }
    });
}

fn visit_section<T: Encode>(canon: &mut Canon<'_>, section: &Result<T, PackageError>) {
    canon.array(|canon| match section {
        Ok(value) => {
            canon.string("ok");
            value.encode(canon);
        }
        Err(error) => {
            canon.string("error");
            error.encode(canon);
        }
    });
}

/// The sections in the dump's order.
pub fn visit_header(canon: &mut Canon<'_>, source: &[u8], package: &Package) {
    visit_section(canon, &Ok(&package.summary));
    visit_section(canon, &Ok(&package.names));
    visit_section(canon, &Ok(&package.soft_object_paths));
    visit_section(canon, &Ok(&package.imports));
    visit_section(canon, &Ok(&package.exports));
    visit_section(canon, &package.read_metadata(source));
    let name = &package.summary.package_name;
    visit_section(canon, &package.asset_registry_dependencies(source, name));
    visit_section(canon, &read_gatherable_text(source, &package.summary));
}

pub fn visit_index(canon: &mut Canon<'_>, source: &[u8]) -> Option<()> {
    let index = HeaderIndex::parse(source, source.len()).ok()?;
    index
        .asset_registry_dependencies(source, &index.summary.package_name)
        .ok()?
        .encode(canon);
    index.export_class_paths().ok()?.encode(canon);
    Some(())
}
