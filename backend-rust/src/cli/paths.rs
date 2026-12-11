//! Caminhos de conta/perfil — port dos helpers de `backend/cli.ts`.

use crate::playground::account::{account_identity_path, account_login_flow_path};
use crate::playground::session::{exists_dir, exists_file, profile_owner, running_worker_pid, AccountPaths};
use std::path::{Path, PathBuf};

pub fn valid_account_name_check(name: &str) -> Result<(), String> {
    if crate::cli::valid_account_name(name) {
        Ok(())
    } else {
        Err(format!("Nome de conta inválido: {name}"))
    }
}

pub fn state_for(root: &Path, name: &str) -> Result<PathBuf, String> {
    valid_account_name_check(name)?;
    Ok(if name == "default" {
        root.to_path_buf()
    } else {
        root.join("accounts").join(name)
    })
}

pub fn account_paths(root: &Path, name: &str) -> Result<AccountPaths, String> {
    let state = state_for(root, name)?;
    Ok(crate::playground::session::account_paths(&state))
}

pub fn has_local_account(root: &Path, name: &str) -> Result<bool, String> {
    let state = state_for(root, name)?;
    Ok(exists_file(&state.join("storage-state.json")) || exists_dir(&state.join("nvidia-playground")))
}

pub fn local_accounts(root: &Path) -> Result<Vec<String>, String> {
    let accounts_dir = root.join("accounts");
    let mut entries: Vec<String> = Vec::new();
    match std::fs::read_dir(&accounts_dir) {
        Ok(rd) => {
            for entry in rd.flatten() {
                let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_dir && crate::cli::valid_account_name(&name) {
                    entries.push(name);
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    entries.sort();
    let mut names = vec!["default".to_string()];
    names.extend(entries);
    names.dedup();
    let mut found = Vec::new();
    for name in names {
        if has_local_account(root, &name)? {
            found.push(name);
        }
    }
    Ok(found)
}

fn mkdir_700(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

pub async fn rename_profile(root: &Path, from: &str, to: &str) -> Result<(), String> {
    let source = account_paths(root, from)?;
    let target = account_paths(root, to)?;
    if !has_local_account(root, from)? {
        return Err(format!("Perfil não encontrado: {from}"));
    }
    if profile_owner(&source.profile).await.is_some() || running_worker_pid(&source.worker).await.is_some() {
        return Err(format!("O perfil {from} está em uso."));
    }
    if has_local_account(root, to)? {
        return Err(format!("Já existe um perfil chamado {to}."));
    }
    let target_state = state_for(root, to)?;
    mkdir_700(&target_state)?;
    let mut moved_profile = false;
    if exists_dir(&source.profile) {
        // Reserva o destino sem sobrescrever outro perfil, mesmo se ele estiver vazio.
        match std::fs::create_dir(&target.profile) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(format!("Já existe um perfil chamado {to}."));
            }
            Err(e) => return Err(e.to_string()),
        }
        match std::fs::rename(&source.profile, &target.profile) {
            Ok(()) => moved_profile = true,
            Err(e) => {
                let _ = std::fs::remove_dir(&target.profile);
                return Err(e.to_string());
            }
        }
    }
    if exists_file(&source.storage_state) {
        if let Err(e) = std::fs::rename(&source.storage_state, &target.storage_state) {
            if moved_profile {
                let _ = std::fs::rename(&target.profile, &source.profile);
            }
            return Err(e.to_string());
        }
    }
    let from_state = state_for(root, from)?;
    for file in [
        account_identity_path(&from_state),
        account_login_flow_path(&from_state),
    ] {
        if !exists_file(&file) {
            continue;
        }
        if let Some(suffix) = file.strip_prefix(&from_state).ok() {
            let destination = target_state.join(suffix);
            let _ = std::fs::rename(&file, destination);
        }
    }
    Ok(())
}
