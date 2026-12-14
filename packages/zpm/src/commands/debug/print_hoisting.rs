use clipanion::cli;
use zpm_utils::tree;

use crate::{error::Error, linker::nm::hoist::{self, Hoister, WorkTree}, project};

/// Print the node_modules hoisting tree
#[cli::command]
#[cli::path("debug", "print-hoisting")]
pub struct PrintHoisting {
    /// Print hoister debug logs
    #[cli::option("-v,--verbose", default = false)]
    verbose: bool,

    /// Format the hoisting tree as JSON
    #[cli::option("-j,--json", default = false)]
    json: bool,
}

impl PrintHoisting {
    pub async fn execute(&self) -> Result<(), Error> {
        let mut project
            = project::Project::new(None).await?;

        project
            .lazy_install().await?;

        let install_state
            = project.install_state.as_ref().unwrap();

        let mut work_tree
            = WorkTree::new(&project, &install_state.resolution_tree);

        let mut hoister
            = Hoister::new(&mut work_tree);

        hoister.set_print_logs(self.verbose);
        hoister.hoist();

        let root_node
            = hoist::TreeRenderer::new(&work_tree).convert();

        let rendering
            = tree::TreeRenderer::new()
                .render(&root_node, self.json);

        print!("{}", rendering);

        Ok(())
    }
}
