# Privacy (draft: have it checked before you publish it)

Diskly works on your Mac. It has no account and no analytics.

- **What it reads:** file and folder names, sizes and dates, on your Mac and on drives you choose to scan. It opens file contents only to find duplicates or similar photos, to show previews of those photos, and to check a copy when you move files to another drive or compress a folder.
- **What it stores:** folder names and sizes, disk and drive readings, your settings and a list of cleaned items, in `~/Library/Application Support/app.diskly.mac`. Delete that folder to erase it all.
- **What it sends:** if "Check for updates" is on (it is by default), Diskly asks GitHub once a week for the latest version of Diskly. The request contains no information about you or your files, though GitHub sees your IP address. Turn it off in Settings. Nothing else leaves your Mac.
