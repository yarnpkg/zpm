const fs = require(`fs`);

const greeting = `Hello from Node.js ${process.version}!`;

fs.writeFileSync(`greeting.txt`, `${greeting}\n`);
console.log(greeting);
