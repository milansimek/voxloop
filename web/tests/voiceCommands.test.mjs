import assert from 'node:assert/strict';
import { after, before, describe, it } from 'node:test';
import { createServer } from 'vite';

let viteServer;
let parseSwitchChatCommand;
let formatSwitchChatMatchQuery;
let isCancelVoiceCommand;
let isUnpinVoiceCommand;

before(async () => {
  viteServer = await createServer({
    root: new URL('..', import.meta.url).pathname,
    logLevel: 'error',
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, hmr: false },
  });
  const mod = await viteServer.ssrLoadModule('/src/lib/voiceCommands.ts');
  parseSwitchChatCommand = mod.parseSwitchChatCommand;
  formatSwitchChatMatchQuery = mod.formatSwitchChatMatchQuery;
  isCancelVoiceCommand = mod.isCancelVoiceCommand;
  isUnpinVoiceCommand = mod.isUnpinVoiceCommand;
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
    assert.equal(parseSwitchChatCommand('Open session ops'), 'ops');
    assert.equal(parseSwitchChatCommand('Show thread Growth Dashboard'), 'Growth Dashboard');
    assert.equal(parseSwitchChatCommand('Go to tab Beacon'), 'Beacon');
    assert.equal(parseSwitchChatCommand('Open the session Etlas'), 'Etlas');
    assert.equal(parseSwitchChatCommand('Show the tab box loop'), 'box loop');
    assert.equal(parseSwitchChatCommand('Go to the thread Alpha'), 'Alpha');
  });

  it('formats switch-chat match queries in Explicit fuzzy mode matching Android', () => {
    assert.equal(formatSwitchChatMatchQuery('ops'), 'send to ops: switch');
    assert.equal(formatSwitchChatMatchQuery('Etlas'), 'send to Etlas: switch');
    assert.equal(formatSwitchChatMatchQuery('box loop'), 'send to box loop: switch');
    assert.equal(formatSwitchChatMatchQuery('Three.js: app'), 'send to Three.js app: switch');
    assert.equal(formatSwitchChatMatchQuery('  '), '');
    assert.equal(
      formatSwitchChatMatchQuery('one two three four five six seven'),
      'one two three four five six seven',
    );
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

describe('isCancelVoiceCommand', () => {
  it('matches standalone cancel utterances with optional leading fillers, trailing please, and punctuation', () => {
    const positives = [
      'cancel',
      'Cancel.',
      'cancel that',
      'Cancel this!',
      'cancel it',
      'cancel message',
      'cancel the message',
      'scratch that',
      'never mind',
      'nevermind',
      'forget it',
      'forget that',
      'discard',
      'discard that',
      'discard message',
      'abort',
      'abort that',
      'abort message',
      'disregard',
      'disregard that',
      'ignore that',
      'Oh, cancel that please.',
      'Uh, wait, actually scratch that!',
      'Um, sorry, never mind.',
      'No, forget it.',
      'Okay, discard message, please.',
      'Well, disregard that.',
      'Hey VoxLoop, cancel the message!',
    ];
    for (const phrase of positives) {
      assert.equal(isCancelVoiceCommand(phrase), true, `expected cancel match for "${phrase}"`);
    }
  });

  it('matches trailing self-cancel suffixes at the end of a longer spoken draft', () => {
    const positives = [
      'Scotty, deploy the build, cancel that.',
      'Check the logs, wait, cancel this please!',
      'Tell Alex to restart nginx — cancel message',
      'Update the staging branch, actually cancel the message.',
      'Send the report to finance, scratch that.',
      'Ask the agent about the PR, never mind.',
      'Check server load, nevermind!',
      'Run the migration now, actually forget it.',
      'Open the dashboard, forget that please.',
      'Deploy to prod, wait, discard that.',
      'Send to Scotty, discard message.',
      'Check the tests, abort message.',
      'Run the build again, disregard that.',
    ];
    for (const phrase of positives) {
      assert.equal(isCancelVoiceCommand(phrase), true, `expected trailing cancel for "${phrase}"`);
    }
  });

  it('rejects normal messages, trailing objects, and "don\'t / do not forget it/that"', () => {
    const negatives = [
      '',
      '   ',
      'cancel the order',
      'please cancel that deployment',
      'never mind the warning, fix the build',
      "don't forget it",
      "Don't forget it.",
      "don't forget that",
      'do not forget it',
      'do not forget that',
      "Hey Scotty, don't forget it please.",
      'Oh, wait, do not forget that.',
      'can you cancel the job?',
      'Tell the user to cancel.',
      'Please discard the old cache files',
      'We should abort the migration if tests fail',
      'Scratch that itch later',
      'Ignore that warning and keep going',
    ];
    for (const phrase of negatives) {
      assert.equal(isCancelVoiceCommand(phrase), false, `expected non-cancel for "${phrase}"`);
    }
  });
});

describe('isUnpinVoiceCommand', () => {
  it('matches standalone unpin commands with optional leading fillers and trailing please/punctuation', () => {
    const positives = [
      'unpin',
      'Unpin.',
      'unpin!',
      'unpin session',
      'unpin chat',
      'unpin target',
      'unpin the session',
      'unpin this chat',
      'unlock session',
      'unlock chat',
      'unlock target',
      'clear pin',
      'clear the pin',
      'remove pin',
      'remove my pin',
      'stop pinning',
      'hey, unpin please.',
      'Okay, unpin session!',
      'Please unlock chat.',
      'Hey VoxLoop, clear pin please',
      'Uh, okay, stop pinning.',
    ];
    for (const phrase of positives) {
      assert.equal(isUnpinVoiceCommand(phrase), true, `expected unpin match for "${phrase}"`);
    }
  });

  it('rejects normal sentences mentioning unpin or unlock in context', () => {
    const negatives = [
      '',
      '   ',
      'add an unpin button',
      'please add an unpin button to the header',
      'unpin the sidebar card and refresh',
      "don't unpin this session",
      'do not unpin',
      'unlock',
      'unlock the door',
      'clear pin code from settings',
      'remove pin icon from the footer',
      'can we stop pinning tabs automatically',
      'tell Alpha to unpin',
    ];
    for (const phrase of negatives) {
      assert.equal(isUnpinVoiceCommand(phrase), false, `expected non-unpin for "${phrase}"`);
    }
  });
});
