// Publish a sanitized snapshot of the active challenges and public score
// boards for the static GitHub Pages demo. Reads only public GET endpoints.
import { writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';

const base = (process.env.DEMO_SERVER_URL || process.argv[2] || 'http://127.0.0.1:8090').replace(/\/+$/, '');
const out = resolve(process.argv[3] || new URL('../docs/data.json', import.meta.url).pathname);

const getJson = async (path) => {
  const res = await fetch(base + path, { headers: { accept: 'application/json' } });
  if (!res.ok) throw new Error(`${path}: HTTP ${res.status}`);
  return res.json();
};

const { challenges } = await getJson('/api/challenges');
const boards = {};
for (const challenge of challenges) {
  const body = await getJson(`/api/leaderboard?challenge=${encodeURIComponent(challenge.id)}&limit=50`);
  boards[challenge.id] = (body.entries || [])
    .map((entry) => {
      const value = challenge.metric === 'time'
        ? (Number(entry.timeMs || 0) / 1000)
        : challenge.metric === 'distance'
          ? Number(entry.distance || 0)
          : Number(entry.lums || 0);
      return {
        name: String(entry.name || 'Player'),
        country: String(entry.country || ''),
        value,
        rank: entry.rank,
        attempts: entry.attempts,
        completed: entry.completed,
        submittedAt: entry.submittedAt,
      };
    })
    .filter((entry) => entry.value > 0);
}

const snapshot = {
  generatedAt: new Date().toISOString(),
  source: 'rayman-legends-online snapshot',
  challenges: challenges.map((c) => ({
    id: c.id,
    period: c.period,
    frequency: c.frequency,
    expert: c.expert,
    map: c.map,
    rule: c.rule,
    metric: c.metric,
    title: c.title,
    startAt: c.startAt,
    endAt: c.endAt,
  })),
  boards,
};
await writeFile(out, JSON.stringify(snapshot, null, 2) + '\n');
console.log(`wrote ${out}: ${challenges.length} challenges, ${Object.values(boards).reduce((n, b) => n + b.length, 0)} scores`);
