# Third-Party Notices

## QuickClipboard

Some features in this project are ported or adapted from
[QuickClipboard](https://github.com/mosheng1/QuickClipboard):

- OCR recognition (`src-tauri/src/app/commands/ocr_cmd.rs`, via the `qcocr` crate)
- Multi-select merge paste (`src-tauri/src/services/clipboard_ops.rs`,
  adapted from `src-tauri/src/services/paste/merge.rs`)
- One-time paste behaviour
- Emoji / symbol panel data ranges (`src/features/emoji/lib/symbolData.ts`,
  adapted from `src/windows/main/components/emoji/emojiData.js`)

Copyright QuickClipboard contributors, mosheng1/QuickClipboard

Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

    http://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.
