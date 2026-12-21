import assert from 'node:assert/strict';
import { after, before, describe, it } from 'node:test';
import { createServer } from 'vite';

let viteServer;
let parseSwitchChatCommand;

before(async () => {
  viteServer = await createServer({
    root: new URL('..', import.meta.url).pathname,
    logLevel: 'error',
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, hmr: false },
  });
  const mod = await viteServer.ssrLoadModule('/src/lib/voiceCommands.ts');
  parseSwitchChatCommand = mod.parseSwitchChatCommand;
});

after(async () => {
  await viteServer?.close();
});

describe('parseSwitchChatCommand comma and punctuation tolerance', () => {
  it('parses switch-chat commands with commas, colons, and pauses between tokens', () => {
    assert.equal(parseSwitchChatCommand('Switch, Chat, VoxLoop'), 'VoxLoop');
    assert.equal(parseSwitchChatCommand('Switch, to chat, Alpha'), 'Alpha');
    assert.equal(parseSwitchChatCommand('Open, chat: Three.js'), 'Three.js');
    assert.equal(
      parseSwitchChatCommand('Hey VoxLoop, switch, chat, Growth Dashboard'),
      'Growth Dashboard',
    );
    assert.equal(parseSwitchChatCommand('Switch, to, the, session: Beta'), 'Beta');
    assert.equal(parseSwitchChatCommand('Switch, chat, to, Alpha!'), 'Alpha');
    assert.equal(parseSwitchChatCommand('Go, to, chat - Alpha'), 'Alpha');
  });

  it('still rejects multi-sentence instructions, normal sentences, and empty targets', () => {
    assert.equal(parseSwitchChatCommand('Switch chat Alpha. Tell him to deploy now.'), null);
    assert.equal(parseSwitchChatCommand('Switch, chat, Alpha. Deploy the release.'), null);
    assert.equal(parseSwitchChatCommand('Please switch the branch to main'), null);
    assert.equal(parseSwitchChatCommand('Switch, chat, to'), null);
    assert.equal(parseSwitchChatCommand('Switch, chat, please'), null);
    assert.equal(parseSwitchChatCommand('Open, chat:'), null);
  });
});
