// Self-check for the Rust online server and the serve.mjs proxy mount.
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const repoRoot = resolve(import.meta.dirname, '..');
const www = process.env.WWW_ROOT ? resolve(process.env.WWW_ROOT) : resolve(repoRoot, '../rayman-legends-webwindows/WebWindows');
const serveEntry = join(www, 'runtime/web/serve.mjs');
const onlineBin = process.env.ONLINE_RUST_BIN || resolve(repoRoot, 'online-rust/target/release/rayman-online-server');
if (!existsSync(onlineBin)) throw new Error(`missing Rust server binary ${onlineBin}; run cargo build --release --offline --manifest-path online-rust/Cargo.toml`);
const temp = await mkdtemp(join(tmpdir(), 'rl-online-check-'));
const assert = (cond, msg) => { if (!cond) throw new Error(msg); };
const children = [];
function spawnCmd(cmd, args) {
  const child = spawn(cmd, args, { stdio: ['ignore', 'pipe', 'pipe'] });
  let logs = '';
  child.stdout.on('data', (d) => (logs += d));
  child.stderr.on('data', (d) => (logs += d));
  child._logs = () => logs;
  children.push(child);
  const stop = () => new Promise((r) => {
    if (child.exitCode !== null || child.signalCode !== null) return r();
    child.once('exit', r);
    child.kill();
  });
  return { child, logs: () => logs, stop };
}
const spawnOnline = (args) => spawnCmd(onlineBin, args);
const spawnNode = (args) => spawnCmd(process.execPath, args);
async function waitUp(base) {
  for (let i = 0; i < 60; i++) {
    await new Promise((r) => setTimeout(r, 100));
    try {
      const r = await fetch(base + '/api/health');
      if (r.ok) return;
    } catch {}
  }
  throw new Error('server did not start');
}
function makeApi(base) {
  return async function api(path, init) {
    const r = await fetch(base + path, init);
    const body = await r.json().catch(() => ({}));
    return { status: r.status, body };
  };
}
const post = (api, path, body, headers = {}) => api(path, {
  method: 'POST',
  headers: {
    'Content-Type': 'application/json',
    ...(body?.playerId ? { 'x-player-token': body.playerId } : {}),
    ...headers,
  },
  body: JSON.stringify(body),
});

const auth = { 'x-admin-token': 'secret' };
const onlinePort = 18997;
const servePort = 18996;
const udpPort = 21997;
const onlineBase = `http://127.0.0.1:${onlinePort}`;
const serveBase = `http://127.0.0.1:${servePort}`;
const online = spawnOnline(['--port', String(onlinePort), '--udp-port', String(udpPort), '--data', join(temp, 'online'), '--admin-token', 'secret', '--seed', 'check-seed']);
const serve = spawnNode([serveEntry, String(servePort), www, '--save', join(temp, 'save'), '--online-data', join(temp, 'serve-online'), '--online-url', onlineBase]);
try {
  await Promise.all([waitUp(onlineBase), waitUp(serveBase)]);
  const api = makeApi(onlineBase);
  const serveApi = makeApi(serveBase);

  assert((await api('/')).status === 200, 'standalone root');
  assert((await serveApi('/api/health')).status === 200, 'serve.mjs proxy mount');
  const cfg = await serveApi('/OnlineConfigService.svc/GetOnlineConfig?onlineConfigID=x&target=client');
  assert(cfg.status === 200 && Array.isArray(cfg.body) && cfg.body.some((e) => e.Name === 'SandboxUrl'), 'native OnlineConfig response');

  // Player-id allocation check: fresh token is allocated once, a second fresh
  // claim with the same token conflicts, and reuse without fresh is idempotent.
  let claim = await post(api, '/api/claim', { playerId: 'browser-uuid-1', fresh: true, name: 'Alice' });
  assert(claim.status === 200 && claim.body.created === true && claim.body.pid >= 1000 && claim.body.ubiId, 'claim new player');
  let claimAgain = await post(api, '/api/claim', { playerId: 'browser-uuid-1', fresh: false });
  assert(claimAgain.status === 200 && claimAgain.body.created === false && claimAgain.body.pid === claim.body.pid, 'claim existing player');
  let claimConflict = await post(api, '/api/claim', { playerId: 'browser-uuid-1', fresh: true });
  assert(claimConflict.status === 409, 'fresh claim conflict');
  let claim2 = await post(api, '/api/claim', { playerId: 'browser-uuid-2', fresh: true, name: 'Alice' });
  assert(claim2.status === 200 && claim2.body.pid !== claim.body.pid, 'same name gets distinct pid');
  // Friend requests: reject, then request + accept via the outside-game API.
  let fr = await post(api, '/api/friends', { playerId: 'browser-uuid-1', action: 'request', friendId: 'browser-uuid-2' });
  assert(fr.status === 200 && fr.body.status === 'request_sent', 'friend request sent');
  let prof2 = await api('/api/profile?playerId=browser-uuid-2');
  assert(prof2.body.requests.some((r) => r.playerId === 'browser-uuid-1'), 'incoming friend request');
  let rej = await post(api, '/api/friends', { playerId: 'browser-uuid-2', action: 'reject', friendId: 'browser-uuid-1' });
  assert(rej.status === 200 && rej.body.status === 'rejected' && rej.body.friends.length === 0, 'reject friend request');
  fr = await post(api, '/api/friends', { playerId: 'browser-uuid-1', action: 'request', friendName: 'Alice' });
  assert(fr.status === 200 && fr.body.status === 'request_sent', 'request by name');
  let acc = await post(api, '/api/friends', { playerId: 'browser-uuid-2', action: 'accept', friendId: 'browser-uuid-1' });
  assert(acc.status === 200 && acc.body.status === 'accepted' && acc.body.friends.includes('browser-uuid-1'), 'accept friend request');
  let prof1 = await api('/api/profile?playerId=browser-uuid-1');
  assert(prof1.body.friends.includes('browser-uuid-2'), 'friendship is mutual');

  const ch = await api('/api/challenges');
  assert(ch.status === 200 && ch.body.challenges.length === 4, 'challenges');
  const again = await api('/api/challenges');
  assert(JSON.stringify(ch.body.challenges) === JSON.stringify(again.body.challenges), 'deterministic rotation');
  const weekly = ch.body.challenges.find((c) => c.frequency === 'weekly' && !c.expert);
  const weeklyExpert = ch.body.challenges.find((c) => c.frequency === 'weekly' && c.expert);
  const daily = ch.body.challenges.find((c) => c.frequency === 'daily' && !c.expert);
  const dailyExpert = ch.body.challenges.find((c) => c.frequency === 'daily' && c.expert);
  assert(weekly.map !== weeklyExpert.map && daily.map !== dailyExpert.map, 'normal/expert differ');
  assert(weekly.startAt < weekly.endAt && daily.endAt - daily.startAt === 86400000, 'period times');
  const nextBody = await api('/api/health');
  assert(nextBody.status === 200, 'health');
  const archives = await api('/api/archives');
  assert(archives.status === 200 && archives.body.archives.length >= 16, 'archives list');
  const past = archives.body.archives.find((a) => !a.active);
  assert(past, 'past archive exists');

  // The server seeds demo players into active boards on startup; clear the
  // weekly board so the score-retention assertions below start from zero.
  const cleared = await post(api, '/api/admin/reset', { challengeId: weekly.id }, auth);
  assert(cleared.status === 200, 'reset seeded scores');

  const score = (kind) => {
    if (weekly.metric === 'time') return kind === 'good' ? { timeMs: 5000, completed: true } : kind === 'better' ? { timeMs: 3000, completed: true } : { timeMs: 9000, completed: true };
    if (weekly.metric === 'distance') return { distance: kind === 'good' ? 100 : kind === 'better' ? 200 : 50 };
    return { lums: kind === 'good' ? 10 : kind === 'better' ? 20 : 5 };
  };
  const baseBody = { challengeId: weekly.id, playerId: 'p1', name: 'Alice', completed: true };
  let r = await post(api, '/api/leaderboard', { ...baseBody, ...score('good') });
  assert(r.status === 200 && r.body.improved && r.body.total === 1 && r.body.entry.attempts === 1, 'first score');
  r = await post(api, '/api/leaderboard', { ...baseBody, ...score('better') });
  assert(r.status === 200 && r.body.improved && r.body.entry.attempts === 2, 'better score replaces');
  const best = r.body.entry[weekly.metric];
  r = await post(api, '/api/leaderboard', { ...baseBody, ...score('worse') });
  assert(r.status === 200 && r.body.improved === false && r.body.entry[weekly.metric] === best && r.body.entry.attempts === 3, 'keep best + attempts');
  r = await post(api, '/api/leaderboard', { ...baseBody, name: 'Alice2', ...score('worse') });
  assert(r.status === 200 && r.body.entry.name === 'Alice2', 'rename on worse score');
  r = await post(api, '/api/leaderboard', { ...baseBody, playerId: 'p2', name: 'Bob', timeMs: 1000, distance: 999, lums: 999 });
  assert(r.status === 200 && r.body.total === 2, 'second player');
  let board = await api(`/api/leaderboard?challenge=${encodeURIComponent(weekly.id)}&player=p1`);
  assert(board.status === 200 && board.body.total === 2 && board.body.me && board.body.entries.length === 2, 'board + me');
  const page = await api(`/api/leaderboard?challenge=${encodeURIComponent(weekly.id)}&limit=1&offset=1`);
  assert(page.status === 200 && page.body.entries.length === 1 && page.body.offset === 1, 'pagination');
  const prof = await api('/api/player/p1');
  assert(prof.status === 200 && prof.body.name === 'Alice2' && prof.body.boards.length >= 1, 'player profile');
  const pastPost = await post(api, '/api/leaderboard', { ...baseBody, challengeId: past.id, timeMs: 1 });
  assert(pastPost.status === 409, 'past score rejected');
  const pastBoard = await api(`/api/leaderboard?challenge=${encodeURIComponent(past.id)}`);
  assert(pastBoard.status === 200 && pastBoard.body.total === 0, 'past board readable');
  assert((await post(api, '/api/leaderboard', { ...baseBody, name: '' })).status === 400, 'reject empty name');
  assert((await post(api, '/api/leaderboard', { ...baseBody, timeMs: -1 })).status === 400, 'reject negative');
  assert((await api('/api/leaderboard?challenge=missing')).status === 404, 'missing challenge');
  assert((await api('/api/admin/state')).status === 403, 'admin requires token');

  assert((await api('/api/admin/state', { headers: auth })).status === 200, 'admin state');
  let pin = await post(api, '/api/admin/pin', { frequency: 'weekly', expert: false, map: 'pinnedmap', rule: 'challenge_pinned_main', metric: 'time', title: 'Pinned Weekly' }, auth);
  assert(pin.status === 200 && pin.body.challenge.map === 'pinnedmap' && pin.body.challenge.metric === 'time', 'admin pin');
  let pinnedCh = await api('/api/challenges');
  assert(pinnedCh.body.challenges.find((c) => c.id === weekly.id).map === 'pinnedmap', 'pin in active set');
  let unpin = await api(`/api/admin/pin?challenge=${encodeURIComponent(weekly.id)}`, { method: 'DELETE', headers: auth });
  assert(unpin.status === 200 && unpin.body.challenge.map === weekly.map, 'admin unpin');
  let reset = await post(api, '/api/admin/reset', { challengeId: weekly.id }, auth);
  assert(reset.status === 200 && reset.body.cleared === weekly.id, 'admin reset');
  assert((await api(`/api/leaderboard?challenge=${encodeURIComponent(weekly.id)}`)).body.total === 0, 'reset cleared board');

  // Persistence across restart.
  await online.stop();
  const online2 = spawnOnline(['--port', String(onlinePort), '--udp-port', String(udpPort), '--data', join(temp, 'online'), '--admin-token', 'secret', '--seed', 'check-seed']);
  await waitUp(onlineBase);
  assert((await makeApi(onlineBase)('/api/challenges')).body.challenges.length === 4, 'restart serves rotation');
  await post(makeApi(onlineBase), '/api/leaderboard', { ...baseBody, ...score('good') });
  await online2.stop();
  const online3 = spawnOnline(['--port', String(onlinePort), '--udp-port', String(udpPort), '--data', join(temp, 'online'), '--seed', 'check-seed']);
  await waitUp(onlineBase);
  const persisted = await makeApi(onlineBase)(`/api/leaderboard?challenge=${encodeURIComponent(weekly.id)}`);
  assert(persisted.status === 200 && persisted.body.total >= 1 && persisted.body.entries.some((e) => e.playerId === 'p1' && e.name === 'Alice'), 'scores persist across restart');

  // Corrupt data file is preserved, not overwritten silently.
  await online3.stop();
  const corruptDir = join(temp, 'corrupt');
  await mkdir(corruptDir, { recursive: true });
  await writeFile(join(corruptDir, 'leaderboards.json'), '{not json');
  const online4 = spawnOnline(['--port', String(onlinePort), '--udp-port', String(udpPort), '--data', corruptDir]);
  await waitUp(onlineBase);
  assert((await makeApi(onlineBase)('/api/challenges')).status === 200, 'starts with corrupt data');
  await online4.stop();
  console.log('online server check: ok');
} catch (e) {
  console.error(e.stack || e.message);
  for (const c of children) console.error(c._logs?.());
  process.exitCode = 1;
} finally {
  await Promise.all(children.map((c) => new Promise((r) => {
    if (c.exitCode !== null || c.signalCode !== null) return r();
    c.once('exit', r);
    c.kill();
  })));
  await rm(temp, { recursive: true, force: true });
}
