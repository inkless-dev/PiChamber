// Regenerates the svc_*.json fixtures: real return values of
// packages/web/server/lib/git/service.js against throwaway repos it creates
// under /tmp/opencode/pcgit-capture/work (with its own GIT_CONFIG_GLOBAL, so
// no user config is read or written). From the repository root:
//   node native/crates/pc-git/tests/fixtures/capture-service.mjs \
//     "$PWD/packages/web/server/lib/git/service.js" native/crates/pc-git/tests/fixtures
// Hashes, dates and relative times change on every run.
import fs from 'fs';
import path from 'path';
import { execFileSync } from 'child_process';

const [servicePath, outDir] = process.argv.slice(2);
const work = '/tmp/opencode/pcgit-capture/work';
fs.rmSync(work, { recursive: true, force: true });
fs.mkdirSync(work, { recursive: true });
const gitconfig = path.join(work, 'gitconfig');
fs.writeFileSync(gitconfig, '[user]\n\tname = Fixture\n\temail = fixture@example.invalid\n[init]\n\tdefaultBranch = main\n[commit]\n\tgpgsign = false\n');
process.env.GIT_CONFIG_GLOBAL = gitconfig;
process.env.GIT_CONFIG_NOSYSTEM = '1';
process.env.PICHAMBER_DATA_DIR = path.join(work, 'data');
process.env.GIT_TERMINAL_PROMPT = '0';

const svc = await import(servicePath);
const git = (cwd, ...args) => execFileSync('git', args, { cwd, encoding: 'utf8', env: process.env });
const write = (name, value) => {
  fs.writeFileSync(path.join(outDir, `svc_${name}.json`), JSON.stringify(value));
  console.log('wrote', name);
};
const wrap = async (fn) => {
  try { return await fn(); } catch (e) { return { error: e.message || String(e) }; }
};

const bare = path.join(work, 'origin.git');
git(work, 'init', '--bare', '-b', 'main', bare);
const repo = path.join(work, 'repo');
git(work, 'clone', bare, repo);
fs.writeFileSync(path.join(repo, 'a.txt'), 'one\ntwo\nthree\n');
fs.writeFileSync(path.join(repo, 'b.txt'), 'bee\n');
fs.writeFileSync(path.join(repo, 'old.txt'), 'old name\n');
fs.writeFileSync(path.join(repo, 'gone.txt'), 'to delete\n');
git(repo, 'add', '.');
git(repo, 'commit', '-m', 'initial', '-m', 'Body line one.\n\nBody line two.');
git(repo, 'push', '-u', 'origin', 'main');

// Mixed working tree.
fs.writeFileSync(path.join(repo, 'a.txt'), 'one\nTWO\nthree\n');
fs.writeFileSync(path.join(repo, 'b.txt'), 'bee staged\n');
git(repo, 'add', 'b.txt');
fs.writeFileSync(path.join(repo, 'b.txt'), 'bee staged then edited\n');
git(repo, 'mv', 'old.txt', 'new.txt');
fs.rmSync(path.join(repo, 'gone.txt'));
fs.mkdirSync(path.join(repo, 'src', 'lib'), { recursive: true });
fs.writeFileSync(path.join(repo, 'src', 'lib', 'untracked.ts'), 'export const x = 1;\n');
fs.writeFileSync(path.join(repo, 'bin.dat'), Buffer.from([0, 1, 2, 3]));
write('status_mixed', await svc.getStatus(repo));
write('status_mixed_light', await svc.getStatus(repo, { mode: 'light' }));
write('diff_untracked', { diff: await svc.getDiff(repo, { path: 'src/lib/untracked.ts' }) });
write('file_diff_binary', await svc.getFileDiff(repo, { path: 'bin.dat' }));

// Stage + commit from index (the panel sends files + stageFiles: []).
await svc.stageFiles(repo, ['a.txt', 'gone.txt']);
write('commit', await svc.commit(repo, 'Second commit', { files: ['a.txt', 'b.txt', 'gone.txt', 'new.txt', 'old.txt'], stageFiles: [] }));

// Stash lifecycle.
write('stash_push', await svc.stashPush(repo, { message: 'wip fixture' }));
write('stash_list', { stashes: await svc.listStashes(repo) });
write('stash_counts', { counts: await svc.countStashFiles(repo, ['stash@{0}']) });
write('stash_apply', await svc.stashApply(repo, { ref: 'stash@{0}' }));
git(repo, 'stash', 'push', '--include-untracked', '-m', 'second');
write('stash_pop', await svc.stashPop(repo, { ref: 'stash@{0}' }));
write('stash_drop', await svc.stashDrop(repo, { ref: 'stash@{0}' }));
write('stash_push_empty', await wrap(async () => {
  git(repo, 'stash', 'push', '--include-untracked', '-m', 'clear');
  return svc.stashPush(repo, { message: '' });
}));

// Ahead of origin, then push.
write('status_ahead', await svc.getStatus(repo));
write('push', await svc.push(repo, {}));

// Behind: another clone pushes, this one fetches then pulls.
const other = path.join(work, 'other');
git(work, 'clone', bare, other);
fs.writeFileSync(path.join(other, 'c.txt'), 'from other\n');
git(other, 'add', '.');
git(other, 'commit', '-m', 'Other commit');
git(other, 'push');
write('fetch', await svc.fetch(repo, { remote: 'origin' }));
write('status_behind', await svc.getStatus(repo));
write('pull', await svc.pull(repo, { remote: 'origin', branch: 'main', rebase: true }));

// Branches.
write('create_branch', await svc.createBranch(repo, 'feature/x', { startPoint: 'main' }));
write('push_new_branch', await svc.push(repo, { remote: 'origin', branch: 'feature/x', options: ['--set-upstream'] }));
write('branches', await svc.getBranches(repo));
write('remotes', await svc.getRemotes(repo));
write('checkout', await svc.checkoutBranch(repo, 'main', {}));
write('rename_branch', await svc.renameBranch(repo, 'feature/x', 'feature/y'));
write('delete_branch', await svc.deleteBranch(repo, 'feature/y', { force: true }));
write('log', await svc.getLog(repo, { maxCount: 5 }));
write('log_all', await svc.getLog(repo, { maxCount: 5, all: true }));
const head = git(repo, 'rev-parse', 'HEAD').trim();
write('commit_files', await svc.getCommitFiles(repo, head));
write('worktrees', await svc.getWorktrees(repo));

// Merge conflict.
git(repo, 'checkout', '-b', 'side');
fs.writeFileSync(path.join(repo, 'a.txt'), 'side\n');
git(repo, 'commit', '-am', 'side change');
git(repo, 'checkout', 'main');
fs.writeFileSync(path.join(repo, 'a.txt'), 'main\n');
git(repo, 'commit', '-am', 'main change');
write('merge_conflict', await svc.merge(repo, { branch: 'side' }));
write('status_merge_conflict', await svc.getStatus(repo));
write('conflict_details_merge', await svc.getConflictDetails(repo));
write('continue_merge_conflict', await svc.continueMerge(repo));
write('abort_merge', await svc.abortMerge(repo));

// Rebase conflict.
git(repo, 'checkout', 'side');
write('rebase_conflict', await svc.rebase(repo, { onto: 'main' }));
write('status_rebase_conflict', await svc.getStatus(repo));
write('abort_rebase', await svc.abortRebase(repo));
git(repo, 'checkout', 'main');
write('merge_clean', await svc.merge(repo, { branch: 'main' }));
console.log('done');
