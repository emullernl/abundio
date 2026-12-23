# Abundio never uses the OS folder dialog

Every folder choice (New Workspace, the Orchestrator folder in Settings ▸ Profiles and on the Orchestrator view's missing-folder card) goes through Abundio's own **Folder picker**, on this computer as on a Host. The OS dialog only sees this computer, so a remote Window already needed a picker of our own; keeping two meant two ways to choose a folder that looked and behaved differently. One picker lists through the host commands (`fs_list_dir`, `fs_home_dir`, `fs_create_folder`, and `fs_roots` for Windows drives), so it behaves the same everywhere and can do what the OS dialog cannot: open where the user's last Workspace went, mark folders that already hold a Workspace, and fill in the Name as the user clicks.

## Consequences

- We lose the native dialog's extras: Finder sidebar favourites, iCloud and network locations, Quick Look. A user reaches those by typing or pasting a path.
- Our code handles Windows paths (drive letters, backslashes, the drive root as the top) itself, in `lib/remoteFolders.ts`.
- File choices on this computer (attachments, `.env` files for a local Workspace) keep the OS file dialog: the file is on this computer and the native dialog's previews matter there.
- File choices on a Host use the **Host file picker**, the file-aware sibling of the Folder picker: `.env` import and export for a Workspace on a Host both offer this computer (the OS file dialog) and the Host (the Host file picker). A Host has no OS dialog Abundio could open, and its Workspace files may not exist on this computer.
