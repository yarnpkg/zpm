// Writes a file that isn't part of the package archive, as native modules
// do when they compile their `build/Release/*.node` bindings.
const fs = require(`fs`);
const path = require(`path`);

const target = path.join(__dirname, `..`, `build`, `Release`, `binding.node`);

fs.mkdirSync(path.dirname(target), {recursive: true});
fs.writeFileSync(target, `built\n`);
