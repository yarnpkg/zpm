module.exports = {
  async constraints({Yarn}) {
    // Every workspace must be released under the same license.
    for (const workspace of Yarn.workspaces()) {
      workspace.set(`license`, `MIT`);
    }
  },
};
