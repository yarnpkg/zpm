use clipanion::cli;
use zpm_parsers::JsonSource;
use zpm_utils::Requirements;

use crate::{error::Error, project::Project};

/// Validate package requirements against the systems of the project
///
/// This debug command prints the systems of `systemSet`, the parsed requirements, and whether any of these systems satisfies them.
///
#[cli::command]
#[cli::path("debug", "check-requirements")]
pub struct CheckRequirements {
    /// Requirements JSON to validate
    requirements: JsonSource<Requirements>,
}

impl CheckRequirements {
    pub async fn execute(&self) -> Result<(), Error> {
        let project
            = Project::new(None).await?;

        let systems
            = project.config.settings.system_sets();

        println!("Systems: {:#?}", systems);
        println!();
        println!("Requirements: {:#?}", self.requirements.value);
        println!();
        println!("Is valid system? {}", self.requirements.value.validate_any(&systems));

        Ok(())
    }
}
