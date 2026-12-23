use std::collections::BTreeSet;

use structs::{ConstraintsDependency, ConstraintsPackage, ConstraintsWorkspace};
use zpm_parsers::JsonDocument;
use zpm_utils::{Path, ToFileString};

use crate::{
    constraints::structs::{ConstraintsContext, ConstraintsOutput}, error::Error, install::InstallState, manifest::Manifest, project::{Project, Workspace}, resolvers::Resolution, script::ScriptEnvironment, tree_resolver::ResolutionTree
};

pub mod apply;
pub mod structs;

pub async fn check_constraints(project: &Project, fix: bool) -> Result<ConstraintsOutput, Error> {
    let install_state
        = project.install_state.as_ref()
            .ok_or(Error::InstallStateNotFound)?;

    let constraints_workspaces
        = project.workspaces.iter()
            .filter_map(|workspace| Some((workspace, workspace.package_json()?)))
            .map(|(workspace, manifest)| to_constraints_workspace(workspace, manifest, install_state))
            .collect::<Result<Vec<_>, _>>()?;

    // A package is listed once: the workspaces as they are in the tree they
    // get their dependencies from, the others as they are in the first tree
    // that has them (cf `InstallState::resolution_trees`). The dependencies
    // on the workspaces of another tree are reported as dependencies on
    // these workspaces as listed here (cf `InstallState::followed_instance`).
    let mut seen_packages
        = BTreeSet::new();

    let mut constraints_packages
        = vec![];

    let mut owned_resolutions
        = install_state.owned_resolutions();

    // The stable sort keeps the order of the trees otherwise
    owned_resolutions.sort_by_key(|(tree_idx, _, resolution)| {
        install_state.locator_resolution_tree_index(&resolution.locator) != Some(*tree_idx)
    });

    for (tree_idx, tree, resolution) in owned_resolutions {
        // Same as for the workspaces: the constraints are about the
        // package.json files
        if project.try_workspace_by_locator(&resolution.locator)?.is_some_and(|workspace| workspace.crate_manifest().is_some()) {
            continue;
        }

        if seen_packages.insert(&resolution.locator) {
            constraints_packages.push(to_constraints_package(&project, install_state, tree_idx, tree, resolution)?);
        }
    }

    let constraints_context = ConstraintsContext {
        workspaces: constraints_workspaces,
        packages: constraints_packages,
    };

    let config_path =
        [".ts", ".mjs", ".cjs"].iter()
            .map(|ext| project.project_cwd.with_join_str(&format!("yarn.config{}", ext)))
            .find(|path| path.fs_exists())
            .ok_or(Error::ConstraintsConfigNotFound)?;

    let script
        = generate_constraints_adapter(&config_path, &constraints_context, fix);

    let temp_dir
        = Path::temp_dir()?;

    let script_path = temp_dir
        .with_join_str("script.js");
    let result_path = temp_dir
        .with_join_str("result.json");

    script_path
        .fs_write_text(&script)?;

    // Attaching the root workspace exposes its binaries, which is what makes
    // the constraints run on the Node.js release the project pins through
    // `@yarnpkg/node` rather than on whichever one happens to be in the PATH.
    ScriptEnvironment::new()?
        .with_project(&project)
        .with_package(&project, &project.root_workspace().locator())?
        .with_cwd(project.project_cwd.clone())
        .enable_shell_forwarding()
        .run_exec("node", &vec![script_path.to_file_string(), result_path.to_file_string()])
        .await?
        .ok()?;

    let result_content = result_path
        .fs_read_prealloc()?;

    // We can't use sonic_rs here (and thus JsonDocument) due to this bug:
    // https://github.com/cloudwego/sonic-rs/issues/181
    let mut output
        = serde_json::from_slice::<ConstraintsOutput>(&result_content)
            .expect("Failed to deserialize ConstraintsOutput");

    output.raw_json = result_content;

    Ok(output)
}

fn generate_constraints_adapter(config_path: &Path, context: &ConstraintsContext, fix: bool) -> String {
    [
        "\"use strict\";\n",
        "\n",
        "const CONFIG_PATH =\n",
        &JsonDocument::to_string(&config_path).unwrap(), ";\n",
        "const SERIALIZED_CONTEXT =\n",
        &JsonDocument::to_string(&JsonDocument::to_string(&context).unwrap()).unwrap(), ";\n",
        &format!("const FIX = {};\n", fix),
        "\n",
        std::include_str!("constraints.tpl.js"),
    ].join("")
}

fn to_constraints_workspace<'a>(workspace: &'a Workspace, manifest: &'a Manifest, install_state: &'a InstallState) -> Result<ConstraintsWorkspace, Error> {
    let tree_idx
        = install_state.workspace_resolution_tree_index(&workspace.name);

    let tree
        = install_state.workspace_resolution_tree(&workspace.name);

    let workspace_resolution = tree.locator_resolutions
        .get(&workspace.locator())
        .expect("Workspace not found in resolution tree");

    let dependencies = manifest.remote.dependencies.iter()
        .map(|(ident, raw_descriptor)| {
            let resolution = if manifest.dev_dependencies.contains_key(ident) {
                None
            } else {
                let descriptor = workspace_resolution.dependencies.get(ident)
                    .expect("Dependency not found in resolution tree");

                let locator = tree.descriptor_to_locator.get(descriptor)
                    .expect("Dependency not found in resolution tree");

                Some(install_state.followed_instance(tree_idx, locator).1)
            };

            ConstraintsDependency {
                ident: ident.clone(),
                range: raw_descriptor.range.clone(),
                dependency_type: "dependencies".to_string(),
                resolution,
            }
        }).collect::<Vec<_>>();

    let peer_dependencies = manifest.remote.peer_dependencies.iter()
        .map(|(ident, range)| ConstraintsDependency {
            ident: ident.clone(),
            range: range.to_range(),
            dependency_type: "peerDependencies".to_string(),
            resolution: None,
        }).collect::<Vec<_>>();

    let dev_dependencies = manifest.dev_dependencies.iter()
        .map(|(ident, raw_descriptor)| {
            let descriptor = workspace_resolution.dependencies.get(ident)
                .expect("Dependency not found in resolution tree");

            let locator = tree.descriptor_to_locator.get(descriptor)
                .expect("Dependency not found in resolution tree");

            ConstraintsDependency {
                ident: ident.clone(),
                range: raw_descriptor.range.clone(),
                dependency_type: "devDependencies".to_string(),
                resolution: Some(install_state.followed_instance(tree_idx, locator).1),
            }
        }).collect::<Vec<_>>();

    Ok(ConstraintsWorkspace {
        cwd: workspace.rel_path.clone(),
        ident: workspace.name.clone(),
        dependencies,
        peer_dependencies,
        dev_dependencies,
    })
}

fn to_constraints_package<'a>(project: &'a Project, install_state: &'a InstallState, tree_idx: usize, tree: &'a ResolutionTree, resolution: &'a Resolution) -> Result<ConstraintsPackage<'a>, Error> {
    let dependencies = resolution.dependencies.iter()
        .map(|(ident, descriptor)| {
            (ident, install_state.followed_instance(tree_idx, tree.descriptor_to_locator.get(descriptor).unwrap()).1)
        }).collect::<Vec<_>>();

    let workspace
        = project.try_workspace_by_locator(&resolution.locator)?
            .map(|workspace| workspace.rel_path.clone());

    Ok(ConstraintsPackage {
        locator: resolution.locator.clone(),
        workspace,
        ident: resolution.locator.ident.clone(),
        version: resolution.version.clone(),
        dependencies,
        peer_dependencies: vec![],
    })
}
