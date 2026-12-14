//! Which project a folder belongs to, for grouping sessions the way Claude's sidebar does:
//! by git repository, with a worktree counted under the repository it was made from.
//! Read from the files git leaves (no `git` run), so it's cheap enough for every refresh.

use std::path::{Path, PathBuf};

/// The project a folder is in: the top of its git repository, the main repository for a
/// worktree (`.git` there is a file pointing into `<main>/.git/worktrees/<name>`), or the
/// folder itself when it isn't in a repository.
pub fn project_root(cwd: &Path) -> PathBuf {
    let mut dir = cwd;
    loop {
        let git = dir.join(".git");
        if git.is_dir() {
            return dir.to_path_buf();
        }
        if git.is_file() {
            return main_of_worktree(dir, &git).unwrap_or_else(|| dir.to_path_buf());
        }
        match dir.parent() {
            Some(p) => dir = p,
            None => return cwd.to_path_buf(),
        }
    }
}

/// `<dir>/.git` is a file: "gitdir: PATH". For a worktree PATH is `<git dir>/worktrees/<name>`,
/// and the git dir is `<main>/.git` (or a bare repository, which is its own project). A
/// submodule's PATH is under `modules/`: it stays a project of its own (None).
fn main_of_worktree(dir: &Path, git_file: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(git_file).ok()?;
    let target = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
    let target = if Path::new(target).is_absolute() { PathBuf::from(target) } else { dir.join(target) };
    let worktrees = target.parent()?;
    if worktrees.file_name()? != "worktrees" {
        return None;
    }
    let git_dir = worktrees.parent()?;
    Some(if git_dir.file_name()? == ".git" { git_dir.parent()?.to_path_buf() } else { git_dir.to_path_buf() })
}

/// The name a project is listed under: its folder's name ("~" for the home folder).
pub fn project_name(root: &Path, home: &Path) -> String {
    if root == home {
        return "~".into();
    }
    root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("plane-repo-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn plain_repo_and_subfolder() {
        let d = tmp("plain");
        fs::create_dir_all(d.join("app/.git")).unwrap();
        fs::create_dir_all(d.join("app/src/deep")).unwrap();
        assert_eq!(project_root(&d.join("app")), d.join("app"));
        assert_eq!(project_root(&d.join("app/src/deep")), d.join("app"));
    }

    #[test]
    fn worktree_counts_under_its_main_repo() {
        let d = tmp("wt");
        fs::create_dir_all(d.join("app/.git/worktrees/fix")).unwrap();
        fs::create_dir_all(d.join("app/.claude/worktrees/fix")).unwrap();
        fs::write(d.join("app/.claude/worktrees/fix/.git"), format!("gitdir: {}\n", d.join("app/.git/worktrees/fix").display())).unwrap();
        assert_eq!(project_root(&d.join("app/.claude/worktrees/fix")), d.join("app"));
        // a worktree somewhere else entirely, with a relative gitdir
        fs::create_dir_all(d.join("elsewhere/fix2")).unwrap();
        fs::create_dir_all(d.join("app/.git/worktrees/fix2")).unwrap();
        fs::write(d.join("elsewhere/fix2/.git"), "gitdir: ../../app/.git/worktrees/fix2\n").unwrap();
        assert_eq!(fs::canonicalize(project_root(&d.join("elsewhere/fix2"))).unwrap(), fs::canonicalize(d.join("app")).unwrap());
    }

    #[test]
    fn bare_repo_worktree_and_submodule() {
        let d = tmp("bare");
        fs::create_dir_all(d.join("repo.git/worktrees/main")).unwrap();
        fs::create_dir_all(d.join("main")).unwrap();
        fs::write(d.join("main/.git"), format!("gitdir: {}\n", d.join("repo.git/worktrees/main").display())).unwrap();
        assert_eq!(project_root(&d.join("main")), d.join("repo.git"));
        // a submodule is a project of its own
        fs::create_dir_all(d.join("sup/.git/modules/lib")).unwrap();
        fs::create_dir_all(d.join("sup/lib")).unwrap();
        fs::write(d.join("sup/lib/.git"), "gitdir: ../.git/modules/lib\n").unwrap();
        assert_eq!(project_root(&d.join("sup/lib")), d.join("sup/lib"));
    }

    #[test]
    fn not_a_repo_and_names() {
        let d = tmp("none");
        fs::create_dir_all(d.join("notes")).unwrap();
        // (the temp folder itself is not inside a repository on any sane machine)
        assert_eq!(project_root(&d.join("notes")), d.join("notes"));
        assert_eq!(project_name(&d.join("notes"), Path::new("/home/x")), "notes");
        assert_eq!(project_name(Path::new("/home/x"), Path::new("/home/x")), "~");
    }
}
