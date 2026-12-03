# A stand-in for a real app: it can't do anything without its dependencies.
# Node.js is slow to start in the sandbox, so all this one does is read
# their manifests.

for dir in node_modules/*; do
  # Yarn links the project itself and scoped/runtime entries too; skip those.
  [ -L "$dir" ] && continue
  [ -f "$dir/package.json" ] || continue

  version=$(sed -n 's/.*"version": "\([^"]*\)".*/\1/p' "$dir/package.json")
  echo "Loaded ${dir#node_modules/} $version"
done
