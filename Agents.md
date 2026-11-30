# AGENTS.md

## General principles

- Prefer simple, maintainable solutions over unnecessary abstractions.
- Keep implementations focused on the requested task. Avoid unrelated refactoring.
- Do not introduce functionality based on hypothetical future requirements.
- Investigate existing implementations before introducing new ones.
- Reuse existing functionality instead of duplicating logic.
- Preserve existing behavior unless a change is explicitly requested.
- Make significant architectural decisions explicit and document their trade-offs.

## Architecture

- Maintain a clear separation between UI, business logic, and platform-specific functionality.
- Keep the engine independent of the UI framework and executable in a headless environment.
- Keep business logic, command execution, and validation in the engine.
- Keep presentation, layout, focus, dialogs, and other transient visual state in the UI.
- Route keyboard shortcuts, toolbar buttons, menus, and other interaction mechanisms through shared commands.
- Maintain a single source of truth for application state.
- Keep platform-specific functionality isolated behind well-defined interfaces.
- Avoid circular dependencies between components.

## Dependencies

- Keep external dependencies to a minimum.
- Prefer the standard library whenever practical.
- If functionality is small, straightforward, and easy to maintain, implement it internally.
- Before introducing a dependency, evaluate its necessity, maintenance status, security, license, transitive dependencies, and platform compatibility.
- Use established libraries for complex or security-critical functionality where appropriate.

## Testing

- Maintain high test coverage, especially for business logic and filesystem operations.
- For every bug fix or review finding, first create a focused failing regression test that reproduces the issue.
- Confirm that the test fails for the expected reason before implementing the fix.
- Verify that the regression test passes after the fix and retain it permanently.
- Every new feature must include appropriate tests.
- Test edge cases, invalid inputs, cancellation, and failure scenarios.
- Prefer deterministic, isolated, and headless tests.
- Use temporary directories and controlled fixtures for filesystem tests.
- Test UI behavior, keyboard navigation, focus management, and command routing where applicable.
- Never remove or weaken existing tests simply to make a change pass.

## Filesystem safety

- Data integrity takes priority over performance and convenience.
- Never silently discard, overwrite, or corrupt user data.
- Handle filesystem errors explicitly and report actionable information.
- Account for files and directories being modified externally during operations.
- Handle symbolic links, permissions, inaccessible files, naming conflicts, and filesystem-specific behavior correctly.
- Ensure interrupted or cancelled operations leave the filesystem in a consistent and recoverable state.
- Preserve source data until a move or replacement operation has completed successfully.
- Use atomic filesystem operations where supported and appropriate.
- Never report an operation as successful before it has actually completed.

## Performance

- Responsiveness and resource efficiency are core project requirements.
- Never block the UI thread with expensive filesystem operations, decoding, or computation.
- Prefer lazy loading and incremental processing over eager loading.
- Avoid unnecessary allocations, copying, filesystem queries, and repeated computation.
- Use bounded queues, caches, and worker pools.
- Support cancellation of expensive or obsolete background tasks.
- Prevent stale asynchronous results from modifying the current application state.
- Prioritize work relevant to the user's current interaction.
- Avoid unnecessary UI repaints and background activity when the application is idle.
- Consider performance on large directories, slow storage devices, and network filesystems.
- Measure performance before introducing complex optimizations.

## User interface and experience

- Prioritize keyboard-driven workflows without compromising mouse usability.
- Maintain consistent behavior across panels, dialogs, menus, and views.
- Make keyboard focus, selection, and the active panel visually distinguishable.
- Respect the focused control when processing keyboard shortcuts.
- Preserve focus, selection, and scroll position when updating views wherever appropriate.
- Provide progress, cancellation, and meaningful feedback for long-running operations.
- Prefer existing UI components, patterns, and styling over introducing new ones.
- Keep the interface compact and functional.
- Avoid unnecessary dialogs, notifications, animations, and interruptions.
- Consider accessibility when implementing interactive controls.

## Cross-platform compatibility

- Maintain compatibility with all supported desktop platforms.
- Do not assume Unix-specific or Windows-specific filesystem behavior.
- Account for differences in path handling, case sensitivity, permissions, symbolic links, and filename restrictions.
- Isolate platform-specific implementations.
- Prefer native platform conventions where they do not compromise consistent application behavior.
- Clearly document platform-specific limitations.

## Rust conventions

- Follow idiomatic Rust practices.
- Prefer explicit error handling over panics.
- Avoid `unwrap()` and `expect()` in production code unless their safety is guaranteed and documented.
- Avoid unnecessary cloning and shared mutable state.
- Avoid `unsafe` unless necessary and explicitly justified.
- Do not suppress compiler or Clippy warnings without justification.
- Use `cargo fmt` and `cargo clippy`.

## Security

- Treat external files, metadata, archives, and plugin inputs as untrusted.
- Validate inputs at trust boundaries.
- Prevent directory traversal and unintended access outside operation targets.
- Do not construct shell commands by concatenating untrusted strings.
- Never log credentials or sensitive file contents.
- Do not weaken security mechanisms to simplify implementation.

## Documentation

- Keep documentation consistent with the implementation.
- Document public interfaces and non-obvious design decisions.
- Comments should explain why something is done rather than repeat what the code does.
- Keep feature specifications and architecture documentation separate from AGENTS.md.
- Update affected documentation when changing externally observable behavior.

## Task completion

Before considering a task complete:

- Run relevant regression, unit, and integration tests.
- Run formatting and linting checks.
- Review changes for regressions, data integrity, performance, security, and unnecessary complexity.
- Update affected documentation.
- Report any checks that could not be executed.
- Summarize significant changes, limitations, and unresolved issues.