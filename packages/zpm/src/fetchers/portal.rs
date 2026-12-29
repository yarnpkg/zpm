use zpm_primitives::{Locator, PortalReference};

use crate::{
    error::Error,
    install::{FetchResult, InstallContext, InstallOpResult},
};

use super::PackageData;

pub fn fetch_locator(context: &InstallContext, _locator: &Locator, params: &PortalReference, dependencies: Vec<InstallOpResult>) -> Result<FetchResult, Error> {
    // The portals that aren't bound to a package are relative to the
    // project (cf `path_crate_locator`)
    let context_directory = match dependencies.first() {
        Some(parent) => parent.as_fetched().package_data.context_directory(),
        None => &context.project.expect("The project is required for fetching unbound portals").project_cwd,
    };

    let package_directory = context_directory
        .with_join_str(&params.path);

    Ok(FetchResult {
        resolution: None,
        package_data: PackageData::Local {
            package_directory,
            is_synthetic_package: false,
        },
    })
}
