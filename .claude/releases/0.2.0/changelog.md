## [0.2.0] - 2026-12-24 - Check for Updates, larger pictures

### Added

- **Extras > Check for Updates** asks GitHub whether there is a newer paintSimple, and offers to open the releases page if there is. paintSimple goes online only when you choose it, and downloads nothing.

### Changed

- **Pasting sizes the canvas without asking**: an empty canvas takes the pasted picture's size, larger or smaller, and any other canvas grows to fit a larger picture. One Undo brings back the old size. If the canvas would get larger than paintSimple can hold, a warning asks before pasting.
- **Pictures can be made four times larger**: up to 268 million pixels (16384 x 16384), the same limit as for opening them. It is lower while there is too little free memory.
