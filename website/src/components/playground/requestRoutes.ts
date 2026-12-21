import type {NetBackend, NetConnection, NetConnectionEvents} from 'unkernel/web';

export type RequestRoute = (request: Request) => Response | Promise<Response>;

// The hosts get their addresses from a block reserved for documentation,
// next to the one fetchRoutes picks its own from (198.51.100.0/24).
const ADDRESS_PREFIX = `203.0.113.`;

const MAX_HEAD_SIZE = 64 * 1024;
const MAX_BODY_SIZE = 4 * 1024 * 1024;

// Headers that describe the connection rather than the request.
const CONNECTION_HEADERS = new Set([`connection`, `content-length`, `host`, `keep-alive`, `transfer-encoding`]);

const HEAD_END = [13, 10, 13, 10];

const encoder = new TextEncoder();
const decoder = new TextDecoder(`latin1`);

function findHeadEnd(bytes: Uint8Array) {
  for (let t = 0; t + HEAD_END.length <= bytes.length; ++t)
    if (HEAD_END.every((byte, offset) => bytes[t + offset] === byte))
      return t;

  return -1;
}

function parseHead(head: string) {
  const [requestLine, ...headerLines] = head.split(`\r\n`);

  const match = requestLine.match(/^([A-Z]+) (\/\S*) HTTP\/1\.[01]$/);
  if (!match)
    return null;

  const headers = new Headers();
  let bodySize = 0;

  for (const line of headerLines) {
    const separator = line.indexOf(`:`);
    if (separator <= 0)
      return null;

    const name = line.slice(0, separator).trim().toLowerCase();
    const value = line.slice(separator + 1).trim();

    // A body whose size isn't announced would have to be decoded; nothing
    // that runs in the sandbox sends its requests that way.
    if (name === `transfer-encoding`)
      return null;

    if (name === `content-length`)
      bodySize = Number(value);

    if (!CONNECTION_HEADERS.has(name)) {
      headers.append(name, value);
    }
  }

  if (!Number.isSafeInteger(bodySize) || bodySize < 0)
    return null;

  return {bodySize, headers, method: match[1], path: match[2]};
}

function refuse(events: NetConnectionEvents, reason: string): NetConnection {
  let destroyed = false;

  queueMicrotask(() => {
    if (!destroyed) {
      events.onClose(new Error(reason));
    }
  });

  return {
    buffered: 0,
    destroy: () => {
      destroyed = true;
    },
    end: () => {},
    pause: () => {},
    resume: () => {},
    write: () => {},
  };
}

/**
 * Answers one request, then closes the connection. The answers are sent in
 * one go, which is fine for what the routes are meant for: short exchanges
 * with a service, not downloads.
 */
function serve(host: string, route: RequestRoute, events: NetConnectionEvents): NetConnection {
  let state: `reading` | `answering` | `closed` = `reading`;
  let received = new Uint8Array(0);

  const close = () => {
    if (state === `closed`)
      return;

    state = `closed`;

    events.onEnd();
    events.onClose(null);
  };

  const answer = (status: number, reason: string, contentType: string | null, body: Uint8Array) => {
    if (state === `closed`)
      return;

    const head = [
      `HTTP/1.1 ${status} ${reason}`,
      ...contentType !== null ? [`Content-Type: ${contentType}`] : [],
      `Content-Length: ${body.length}`,
      `Connection: close`,
    ];

    events.onData(encoder.encode(`${head.join(`\r\n`)}\r\n\r\n`));

    if (body.length > 0)
      events.onData(body);

    close();
  };

  const fail = (status: number, reason: string, details = reason) => {
    answer(status, reason, `text/plain`, encoder.encode(`${details}\n`));
  };

  const run = async (request: Request) => {
    let response: Response;
    let body: Uint8Array;

    try {
      response = await route(request);
      body = new Uint8Array(await response.arrayBuffer());
    } catch (error) {
      fail(503, `Service Unavailable`, `fetch failed: ${error instanceof Error ? error.message : String(error)}`);
      return;
    }

    // The pages fetch over HTTP/2, which has no reason phrases.
    const reason = response.statusText || (response.ok ? `OK` : `Error`);

    answer(response.status, reason, response.headers.get(`content-type`), body);
  };

  const read = () => {
    const headEnd = findHeadEnd(received);

    if (headEnd === -1) {
      if (received.length > MAX_HEAD_SIZE)
        fail(431, `Request Header Fields Too Large`);

      return;
    }

    const head = parseHead(decoder.decode(received.subarray(0, headEnd)));

    if (head === null) {
      fail(400, `Bad Request`);
      return;
    }

    if (head.bodySize > MAX_BODY_SIZE) {
      fail(413, `Payload Too Large`);
      return;
    }

    const bodyStart = headEnd + HEAD_END.length;
    if (received.length < bodyStart + head.bodySize)
      return;

    state = `answering`;

    const hasBody = head.method !== `GET` && head.method !== `HEAD`;

    run(new Request(`http://${host}${head.path}`, {
      body: hasBody ? received.slice(bodyStart, bodyStart + head.bodySize) : undefined,
      headers: head.headers,
      method: head.method,
    }));
  };

  queueMicrotask(() => {
    if (state !== `closed`) {
      events.onConnect();
    }
  });

  return {
    buffered: 0,
    destroy: () => {
      state = `closed`;
    },
    end: () => {
      // The guest is done sending; what it sent so far is all there will be.
      if (state === `reading`) {
        close();
      }
    },
    pause: () => {},
    resume: () => {},
    write: data => {
      if (state !== `reading`)
        return;

      const next = new Uint8Array(received.length + data.length);
      next.set(received);
      next.set(data, received.length);
      received = next;

      read();
    },
  };
}

/**
 * Wraps a network backend so that the HTTP requests made to some hosts are
 * answered by the page, like fetchRoutes does, except that the requests can
 * carry a body (fetchRoutes only takes GET and HEAD requests).
 */
export function requestRoutes(inner: NetBackend, routes: Record<string, RequestRoute>): NetBackend {
  const hosts = Object.entries(routes).map(([name, route], index) => ({
    address: `${ADDRESS_PREFIX}${index + 1}`,
    name: name.toLowerCase(),
    route,
  }));

  const find = (host: string) => {
    const normalized = host.toLowerCase().replace(/\.$/, ``);
    return hosts.find(entry => entry.name === normalized || entry.address === normalized);
  };

  return {
    close: () => {
      inner.close?.();
    },
    connect: (address, events) => {
      const entry = find(address.host);
      if (!entry)
        return inner.connect(address, events);

      if (address.port !== 80)
        return refuse(events, `${entry.name} only answers plain HTTP requests`);

      return serve(entry.name, entry.route, events);
    },
    lookup: async name => {
      const entry = find(name);
      return entry ? [entry.address] : await inner.lookup(name);
    },
  };
}
