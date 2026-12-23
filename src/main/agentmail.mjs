/* ── agentmail.mjs — AgentMail inbox for SILO's agent ─────────────────
   Gives the agent its own mailbox: creates an inbox, sends and replies
   to mail, and receives replies through a Svix-signature-verified
   webhook or a WebSocket subscription.

   Configuration is read from the environment (a git-ignored .env in the
   project root is loaded when present):
     AGENTMAIL_API_KEY        — API key from console.agentmail.to
     AGENTMAIL_WEBHOOK_SECRET — signing secret (whsec_...) of the webhook

   Usage:
     npm run agentmail -- inbox
     npm run agentmail -- send --to you@example.com --subject "Hello" --text "Hi"
     npm run agentmail -- reply --message-id <id> --text "Thanks"
     npm run agentmail -- listen --inbox <inbox@agentmail.to>
     npm run agentmail -- webhook --port 3333
   ─────────────────────────────────────────────────────────────────── */

import { createServer } from 'node:http';
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { AgentMailClient } from 'agentmail';
import { Webhook } from 'svix';

const PROJECT_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const INBOX_CLIENT_ID = 'silo-agent-inbox';
const INBOX_DISPLAY_NAME = 'SILO Agent';
const DEFAULT_WEBHOOK_PATH = '/agentmail/webhook';
const DEFAULT_WEBHOOK_PORT = 3333;

/* ═════════════════════════════════════════════════════════════════════
   Configuration
   ═════════════════════════════════════════════════════════════════════*/

/** Load the project's git-ignored .env without adding a dotenv dependency. */
export function loadLocalEnv() {
  if (typeof process.loadEnvFile !== 'function') return;

  const envFile = path.join(PROJECT_ROOT, '.env');
  if (!existsSync(envFile)) return;

  try {
    process.loadEnvFile(envFile);
  } catch (error) {
    console.warn(`agentmail: could not read .env (${error.message})`);
  }
}

/** Read AgentMail credentials from the environment. Secrets never live in code. */
export function readConfig(env = process.env) {
  const apiKey = (env.AGENTMAIL_API_KEY || '').trim();
  const webhookSecret = (env.AGENTMAIL_WEBHOOK_SECRET || '').trim();

  if (!apiKey) {
    throw new Error(
      'AGENTMAIL_API_KEY is not set — copy .env.example to .env and paste the key from console.agentmail.to'
    );
  }

  return { apiKey, webhookSecret };
}

/** Create the AgentMail client used by every call below. */
export function createAgentMailClient(apiKey) {
  const key = apiKey || readConfig().apiKey;
  return new AgentMailClient({ apiKey: key });
}

/* ═════════════════════════════════════════════════════════════════════
   Inbox, sending and replying
   ═════════════════════════════════════════════════════════════════════*/

/**
 * Reuse the agent's inbox when it already exists, otherwise create it.
 * The clientId makes inbox creation safe to retry.
 */
export async function ensureInbox(
  client,
  { clientId = INBOX_CLIENT_ID, displayName = INBOX_DISPLAY_NAME } = {}
) {
  const { inboxes } = await client.inboxes.list({ limit: 100 });
  const existing = inboxes.find((inbox) => inbox.clientId === clientId);
  if (existing) return existing;

  return client.inboxes.create({ clientId, displayName });
}

/** Send a new message from the agent's inbox. */
export async function sendMessage(client, { to, subject, text }) {
  const inbox = await ensureInbox(client);

  await client.inboxes.messages.send(inbox.inboxId, { to, subject, text });
  console.log(`agentmail: sent "${subject}" from ${inbox.email} to ${to}`);

  return inbox;
}

/** Reply inside the thread of an existing message. */
export async function replyToMessage(client, { inboxId, messageId, text }) {
  await client.inboxes.messages.reply(inboxId, messageId, { text });
  console.log(`agentmail: replied to message ${messageId} from inbox ${inboxId}`);
}

/* ═════════════════════════════════════════════════════════════════════
   Acting on inbound replies
   ═════════════════════════════════════════════════════════════════════*/

function senderOf(message) {
  const from = message.from;
  if (typeof from === 'string') return from;
  return from?.address || from?.email || 'unknown sender';
}

function acknowledgementFor(summary) {
  const quoted = summary.text
    ? summary.text
        .split('\n')
        .slice(0, 3)
        .map((line) => `> ${line}`)
        .join('\n')
    : '';

  return ['Thanks — this reply reached the SILO agent inbox.', '', quoted].filter(Boolean).join('\n');
}

/**
 * Act on one received message: hand it to the caller's handler, then reply in
 * the same thread (unless the handler returns null to stay silent).
 */
export async function handleInboundMessage(client, message, { onMessage } = {}) {
  const summary = {
    inboxId: message.inboxId,
    messageId: message.messageId,
    threadId: message.threadId,
    from: senderOf(message),
    subject: message.subject || '(no subject)',
    text: message.extractedText || message.text || '',
  };

  const action = await onMessage?.(summary);
  if (action === null) return null;

  const text = action?.text || acknowledgementFor(summary);
  await client.inboxes.messages.reply(summary.inboxId, summary.messageId, { text });
  console.log(`agentmail: replied to ${summary.from} — ${summary.subject}`);

  return { ...summary, replyText: text };
}

/* ═════════════════════════════════════════════════════════════════════
   Receiving: signature-verified webhook
   ═════════════════════════════════════════════════════════════════════*/

function readRawBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    req.on('data', (chunk) => chunks.push(chunk));
    req.on('end', () => resolve(Buffer.concat(chunks)));
    req.on('error', reject);
  });
}

/**
 * Build a request handler that verifies the Svix signature before acting.
 * The raw body is required: verification must see the exact bytes sent.
 */
export function createWebhookHandler({ client, secret, onMessage } = {}) {
  const webhookSecret = secret || readConfig().webhookSecret;
  if (!webhookSecret) {
    throw new Error(
      'AGENTMAIL_WEBHOOK_SECRET is not set — copy .env.example to .env and paste the signing secret of your AgentMail webhook'
    );
  }

  const verifier = new Webhook(webhookSecret);

  return async function agentMailWebhook(req, res) {
    if (req.method !== 'POST') {
      res.writeHead(405).end();
      return;
    }

    let event;
    try {
      event = verifier.verify(await readRawBody(req), req.headers);
    } catch (error) {
      console.warn(`agentmail: rejected webhook with an invalid signature (${error.message})`);
      res.writeHead(400).end();
      return;
    }

    // Acknowledge first: AgentMail counts a slow response as a failed delivery.
    res.writeHead(204).end();

    // message.sent and friends are ignored so the agent never answers itself.
    if (event.event_type !== 'message.received') return;

    handleInboundMessage(client, event.message, { onMessage }).catch((error) => {
      console.error(`agentmail: could not answer ${event.message?.messageId} (${error.message})`);
    });
  };
}

/** Serve the webhook locally on http://127.0.0.1:<port>/agentmail/webhook. */
export function startWebhookServer({
  client,
  secret,
  port = DEFAULT_WEBHOOK_PORT,
  pathname = DEFAULT_WEBHOOK_PATH,
  onMessage,
} = {}) {
  const handleWebhook = createWebhookHandler({ client, secret, onMessage });

  const server = createServer((req, res) => {
    const { pathname: requestPath } = new URL(req.url || '/', 'http://127.0.0.1');
    if (requestPath !== pathname) {
      res.writeHead(404).end();
      return;
    }
    handleWebhook(req, res);
  });

  server.listen(port, '127.0.0.1', () => {
    const boundPort = server.address()?.port ?? port;
    console.log(`agentmail: webhook listening on http://127.0.0.1:${boundPort}${pathname}`);
  });

  return server;
}

/* ═════════════════════════════════════════════════════════════════════
   Receiving: WebSocket subscription
   ═════════════════════════════════════════════════════════════════════*/

/** Subscribe to message.received events for one inbox over the SDK WebSocket. */
export async function listenForReplies({ client, inboxId, onMessage } = {}) {
  const socket = await client.websockets.connect();

  socket.on('open', () => {
    socket.sendSubscribe({
      type: 'subscribe',
      inboxIds: [inboxId],
      eventTypes: ['message.received'],
    });
  });

  socket.on('message', (event) => {
    if (event.type === 'subscribed') {
      console.log(`agentmail: listening on ${event.inboxIds.join(', ')}`);
      return;
    }
    if (event.type !== 'event' || event.eventType !== 'message.received') return;

    handleInboundMessage(client, event.message, { onMessage }).catch((error) => {
      console.error(`agentmail: could not answer ${event.message?.messageId} (${error.message})`);
    });
  });

  socket.on('error', (error) => {
    console.error(`agentmail: WebSocket error (${error.message})`);
  });

  socket.on('close', (event) => {
    console.log(`agentmail: WebSocket closed (${event.code} ${event.reason || ''})`.trim());
  });

  return socket;
}

/* ═════════════════════════════════════════════════════════════════════
   CLI
   ═════════════════════════════════════════════════════════════════════*/

const USAGE = `Usage: npm run agentmail -- <command> [options]

  inbox                                      Create or show the agent's inbox
  send --to <addr> --subject <s> --text <t>  Send a message from that inbox
  reply --message-id <id> --text <t>         Reply in an existing thread
        [--inbox <inbox id>]
  listen [--inbox <inbox id>]                Answer replies over a WebSocket
  webhook [--port <port>] [--inbox <inbox id>]
                                             Answer replies through a signed
                                             webhook (needs
                                             AGENTMAIL_WEBHOOK_SECRET)`;

function parseArgs(argv) {
  const [command, ...rest] = argv;
  const flags = {};

  for (let index = 0; index < rest.length; index += 1) {
    const arg = rest[index];
    if (!arg.startsWith('--')) continue;

    const key = arg.slice(2);
    const next = rest[index + 1];
    if (next === undefined || next.startsWith('--')) {
      flags[key] = true;
    } else {
      flags[key] = next;
      index += 1;
    }
  }

  return { command, flags };
}

function requireFlags(flags, names) {
  const missing = names.filter((name) => !flags[name] || flags[name] === true);
  if (missing.length > 0) {
    throw new Error(`missing ${missing.map((name) => `--${name}`).join(', ')}\n\n${USAGE}`);
  }
}

async function resolveInboxId(client, flags) {
  if (flags.inbox && flags.inbox !== true) return flags.inbox;
  const inbox = await ensureInbox(client);
  return inbox.inboxId;
}

export async function main(argv = process.argv.slice(2)) {
  loadLocalEnv();
  const { command, flags } = parseArgs(argv);

  if (!command || command === 'help' || flags.help === true) {
    console.log(USAGE);
    return;
  }

  const client = createAgentMailClient();

  switch (command) {
    case 'inbox': {
      const inbox = await ensureInbox(client);
      console.log(`agentmail inbox: ${inbox.email} (${inbox.inboxId})`);
      return;
    }
    case 'send': {
      requireFlags(flags, ['to', 'text']);
      await sendMessage(client, {
        to: flags.to,
        subject: flags.subject && flags.subject !== true ? flags.subject : 'Message from the SILO agent',
        text: flags.text,
      });
      return;
    }
    case 'reply': {
      requireFlags(flags, ['message-id', 'text']);
      await replyToMessage(client, {
        inboxId: await resolveInboxId(client, flags),
        messageId: flags['message-id'],
        text: flags.text,
      });
      return;
    }
    case 'listen': {
      await listenForReplies({ client, inboxId: await resolveInboxId(client, flags) });
      return;
    }
    case 'webhook': {
      const port = Number(flags.port && flags.port !== true ? flags.port : DEFAULT_WEBHOOK_PORT);
      if (!Number.isInteger(port) || port <= 0) throw new Error(`invalid --port ${flags.port}`);
      await resolveInboxId(client, flags); // fail early on a bad key
      startWebhookServer({ client, port });
      return;
    }
    default:
      console.error(`agentmail: unknown command "${command}"\n\n${USAGE}`);
      process.exitCode = 1;
  }
}

const invokedDirectly = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (invokedDirectly) {
  main().catch((error) => {
    console.error(`agentmail: ${error.message}`);
    process.exitCode = 1;
  });
}