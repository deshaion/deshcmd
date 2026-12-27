//! v1 accepts platform runtime imports. Plugin-specific libraries must be
//! linked statically into the viewer to avoid process-wide name collisions.
use crate::{MAX_PACKAGE_BYTES, native::LoadError};
use goblin::{Object, elf, mach, pe};
use std::{fs::File, io::Read, path::Path};

pub(super) fn validate(path: &Path) -> Result<(), LoadError> {
    let file = File::open(path).map_err(|error| LoadError::Io(error.to_string()))?;
    let mut bytes = Vec::new();
    file.take(MAX_PACKAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| LoadError::Io(error.to_string()))?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(policy_error("viewer binary exceeds the package size limit"));
    }
    let image = Object::parse(&bytes).map_err(|error| policy_error(error.to_string()))?;
    match image {
        Object::Elf(image) if cfg!(target_os = "linux") => validate_elf(&image),
        Object::Mach(image) if cfg!(target_os = "macos") => match image {
            mach::Mach::Binary(image) => validate_mach(&image),
            mach::Mach::Fat(images) => {
                for image in &images {
                    match image.map_err(|error| policy_error(error.to_string()))? {
                        mach::SingleArch::MachO(image) => validate_mach(&image)?,
                        _ => return Err(policy_error("expected a Mach-O dylib slice")),
                    }
                }
                Ok(())
            }
        },
        Object::PE(image) if cfg!(windows) => validate_pe(&image),
        _ => Err(policy_error(
            "expected a native shared library for this platform",
        )),
    }
}

fn policy_error(detail: impl Into<String>) -> LoadError {
    LoadError::Dependencies(detail.into())
}

fn require_platform_import(name: &str, allowed: bool) -> Result<(), LoadError> {
    if allowed {
        Ok(())
    } else {
        Err(policy_error(format!(
            "unsupported dynamic dependency {name:?}. Link plugin-specific dependencies statically"
        )))
    }
}

fn validate_elf(image: &elf::Elf<'_>) -> Result<(), LoadError> {
    use elf::dynamic::*;
    // GNU/Solaris DT_AUXILIARY and DT_FILTER name extra loaded objects.
    const AUXILIARY: u64 = 0x7fff_fffd;
    const FILTER: u64 = 0x7fff_ffff;
    let dynamic = image
        .dynamic
        .as_ref()
        .filter(|_| image.header.e_type == elf::header::ET_DYN)
        .ok_or_else(|| policy_error("expected a dynamic ELF shared library"))?;
    for entry in &dynamic.dyns {
        match entry.d_tag {
            DT_NEEDED => {
                let name = usize::try_from(entry.d_val)
                    .ok()
                    .and_then(|index| image.dynstrtab.get_at(index))
                    .ok_or_else(|| policy_error("invalid ELF dependency name"))?;
                require_platform_import(
                    name,
                    matches!(
                        name,
                        "libc.so.6"
                            | "libm.so.6"
                            | "libgcc_s.so.1"
                            | "libdl.so.2"
                            | "libpthread.so.0"
                            | "librt.so.1"
                            | "ld-linux-x86-64.so.2"
                            | "ld-linux-aarch64.so.1"
                            | "ld-linux.so.2"
                            | "libc.musl-x86_64.so.1"
                            | "libc.musl-aarch64.so.1"
                    ),
                )?;
            }
            DT_RPATH | DT_RUNPATH | DT_CONFIG | DT_AUDIT | DT_DEPAUDIT | FILTER | AUXILIARY => {
                return Err(policy_error(
                    "ELF viewer declares a custom dependency search or load directive",
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

fn validate_mach(image: &mach::MachO<'_>) -> Result<(), LoadError> {
    if image.header.filetype != mach::header::MH_DYLIB {
        return Err(policy_error("expected a Mach-O dylib"));
    }
    if !image.rpaths.is_empty()
        || image
            .load_commands
            .iter()
            .any(|command| command.command.cmd() == mach::load_command::LC_DYLD_ENVIRONMENT)
    {
        return Err(policy_error(
            "Mach-O viewer declares a custom dependency search or load directive",
        ));
    }
    // Goblin reserves the first entry to represent the image itself.
    for name in image.libs.iter().skip(1) {
        let path = Path::new(name);
        require_platform_import(
            name,
            (path.starts_with("/usr/lib") || path.starts_with("/System/Library/Frameworks"))
                && !path
                    .components()
                    .any(|part| part == std::path::Component::ParentDir),
        )?;
    }
    Ok(())
}

fn validate_pe(image: &pe::PE<'_>) -> Result<(), LoadError> {
    if !image.is_lib {
        return Err(policy_error("expected a PE DLL"));
    }
    if image.header.optional_header.as_ref().is_some_and(|header| {
        header
            .data_directories
            .get_delay_import_descriptor()
            .is_some()
    }) {
        return Err(policy_error("PE viewer declares delayed imports"));
    }
    for name in &image.libraries {
        require_platform_import(name, is_windows_platform_import(name))?;
    }
    Ok(())
}

fn is_windows_platform_import(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let api_set = !lower.contains(['/', '\\', ':'])
        && lower.starts_with("api-ms-win-")
        && lower.ends_with(".dll");
    api_set
        || matches!(
            lower.as_str(),
            "kernel32.dll"
                | "kernelbase.dll"
                | "ntdll.dll"
                | "advapi32.dll"
                | "bcrypt.dll"
                | "bcryptprimitives.dll" // Rust std imports ProcessPrng.
                | "userenv.dll"
                | "ws2_32.dll"
                | "msvcrt.dll"
                | "ucrtbase.dll"
                | "vcruntime140.dll"
                | "vcruntime140_1.dll"
                | "ole32.dll"
                | "shell32.dll"
                | "user32.dll"
                | "dbghelp.dll"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_windows_process_prng_system_dll() {
        for name in ["bcryptprimitives.dll", "BCryptPrimitives.DLL"] {
            require_platform_import(name, is_windows_platform_import(name)).unwrap();
        }
        for name in [
            r"private\bcryptprimitives.dll",
            "bcryptprimitives-extra.dll",
        ] {
            assert!(require_platform_import(name, is_windows_platform_import(name)).is_err());
        }
    }
}
