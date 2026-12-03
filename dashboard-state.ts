import { Database } from "bun:sqlite";

export function openDashboardState(path: string) {
  const db = new Database(path, { create: true });
  db.exec("PRAGMA busy_timeout = 3000");
  db.exec(`
    CREATE TABLE IF NOT EXISTS usage (
      day TEXT NOT NULL, model TEXT NOT NULL, calls INTEGER NOT NULL,
      tokens INTEGER NOT NULL, measured INTEGER NOT NULL, longest INTEGER NOT NULL,
      PRIMARY KEY (day, model)
    );
    CREATE TABLE IF NOT EXISTS mascots (id TEXT PRIMARY KEY, name TEXT, shape TEXT, color TEXT);
    CREATE TABLE IF NOT EXISTS usage_by_account (
      day TEXT NOT NULL, model TEXT NOT NULL, account TEXT NOT NULL,
      calls INTEGER NOT NULL, tokens INTEGER NOT NULL, measured INTEGER NOT NULL, longest INTEGER NOT NULL,
      PRIMARY KEY (day, model, account)
    );
  `);
  const record = db.prepare(`
    INSERT INTO usage_by_account VALUES (?, ?, ?, 1, ?, ?, ?)
    ON CONFLICT(day, model, account) DO UPDATE SET calls = calls + 1,
      tokens = tokens + excluded.tokens, measured = measured + excluded.measured,
      longest = MAX(longest, excluded.longest)
  `);
  return {
    record(model: string, account: string, tokens: number | undefined, elapsed: number) {
      record.run(new Date().toISOString().slice(0, 10), model, account, tokens ?? 0, tokens === undefined ? 0 : 1, elapsed);
    },
    usage() {
      return db.query(`
        SELECT day, model, NULL AS account, calls, tokens, measured, longest FROM usage
        UNION ALL SELECT day, model, account, calls, tokens, measured, longest FROM usage_by_account
        ORDER BY day, model, account
      `).all();
    },
    mascots() {
      return db.query("SELECT * FROM mascots").all();
    },
    mascot(id: string, name: string, shape: string, color: string) {
      db.run("INSERT OR REPLACE INTO mascots VALUES (?, ?, ?, ?)", [id, name, shape, color]);
    },
    rename(from: string, to: string) {
      if (from === to) return;
      db.transaction(() => {
        db.run("DELETE FROM mascots WHERE id = ?", [to]);
        db.run("UPDATE mascots SET id = ? WHERE id = ?", [to, from]);
        db.run(`
          INSERT INTO usage_by_account SELECT day, model, ?, calls, tokens, measured, longest FROM usage_by_account
          WHERE account = ?
          ON CONFLICT(day, model, account) DO UPDATE SET calls = calls + excluded.calls,
            tokens = tokens + excluded.tokens, measured = measured + excluded.measured, longest = MAX(longest, excluded.longest)
        `, [to, from]);
        db.run("DELETE FROM usage_by_account WHERE account = ?", [from]);
      })();
    },
    remove(id: string) {
      db.run("DELETE FROM mascots WHERE id = ?", [id]);
    },
    close: () => db.close(),
  };
}
