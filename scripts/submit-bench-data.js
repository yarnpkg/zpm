const fs = require(`fs`);
const https = require(`https`);
const path = require(`path`);

// At the moment berry uses 4, so for zpm we start from 8.
const ITERATION = 8;

const packageManager = process.argv[2];
const testName = process.argv[3];

const benchDir = process.argv[4];
const entries = fs.readdirSync(benchDir);

const PLATFORMS = [`linux`, `macos`];
const DEFAULT_PLATFORM = `linux`;

const platform = process.argv[5] ?? DEFAULT_PLATFORM;
if (!PLATFORMS.includes(platform)) {
  console.error(`Invalid platform ${platform} (expected one of ${PLATFORMS.join(`, `)})`);
  process.exit(1);
}

// https://repo.yarnpkg.com/benchmarks (which feeds the website) aggregates
// the metric by `subtest`, `test` and `pm` only: results sharing those three
// tags get averaged together, whatever their other tags. The results of the
// platforms other than Linux are thus reported under their own test name
// (`next-macos`), which the website turns back into a project + platform.
const testTag = platform === DEFAULT_PLATFORM
  ? testName
  : `${testName}-${platform}`;

// bench-run.sh records the exact version it measured, which
// https://repo.yarnpkg.com/benchmarks attaches to each point so that the
// website displays it instead of guessing it from the registry. Yarn 6 is left out: it's built from the
// current commit, so its version changes on every push and would only add
// one Datadog series per commit.
const versionPath = path.join(benchDir, `bench-version.txt`);
const version = packageManager !== `zpm` && fs.existsSync(versionPath)
  ? fs.readFileSync(versionPath, `utf8`).trim()
  : null;

// Datadog lowercases tags and replaces the characters it doesn't support,
// so anything that isn't a plain version is better left out
const VERSION_TAG = /^[0-9]+\.[0-9]+\.[0-9]+(-[0-9a-z.-]+)?$/;
if (version !== null && !VERSION_TAG.test(version))
  console.warn(`Unexpected version ${JSON.stringify(version)}; it won't be reported`);

const versionTags = version !== null && VERSION_TAG.test(version)
  ? [`version:${version}`]
  : [];

const BENCHMARK = /^bench-(.*)\.json$/;
const benchmarkEntries = entries.filter(entry => {
  return entry.match(BENCHMARK);
});

// We round down at the nearest hour so that all tests
// make their reports at roughly the same time
const now = Math.floor(Date.now() / 1000);
const roundedNow = now - (now % 3600);

const series = [];

for (const entry of benchmarkEntries) {
  const subtestName = entry.match(BENCHMARK)[1];

  const data = JSON.parse(fs.readFileSync(path.join(benchDir, entry), `utf8`));
  const points = [[roundedNow, data.results[0].mean]];

  series.push({
    metric: `perftest.duration`,
    type: `gauge`,
    tags: [`pm:${packageManager}`, `test:${testTag}`, `subtest:${subtestName}`, `os:${platform}`, `iteration:${ITERATION}`, ...versionTags],
    points: points.map(([timestamp, value]) => [timestamp, value]),
  });
}

// bench-run.sh exits successfully without results for the combinations
// it skips (it prints the reason as a warning)
if (series.length === 0) {
  console.log(`No benchmark results found in ${benchDir}; nothing to submit`);
  process.exit(0);
}

if (process.env.DD_API_KEY) {
  const data = JSON.stringify({series}, null, 2);

  const req = https.request(`https://api.datadoghq.eu/api/v1/series?api_key=${process.env.DD_API_KEY}`, {
    method: `POST`,
    headers: {
      [`Content-Type`]: `application/json`,
    },
  }, res => {
    console.log(`Data submitted; received status ${res.statusCode}`);
    if (res.statusCode < 200 || res.statusCode >= 300)
      process.exitCode = 1;

    res.resume();
  });

  req.on(`error`, e => {
    console.error(`problem with request: ${e.message}`);
    process.exitCode = 1;
  });

  req.write(data);
  req.end();
}
