package si.goat.mobile.ui.features.library

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

/** RN apps/mobile/src/i18n/translations, exact copy for the Library surface. */
@Composable
internal fun libraryText(english: String): String {
    val resource = when (english) {
        "1 conflict" -> R.string.library_rn_14399b6cb5481930
        "1 file" -> R.string.library_rn_5107e62199e1334f
        "1 memory file" -> R.string.library_rn_d8b9dcb36aee9207
        "All" -> R.string.library_rn_045741aa62df51f8
        "All bots" -> R.string.library_rn_b0308ee4fec094fa
        "All memory" -> R.string.library_rn_85337a8f34354a48
        "Artifact" -> R.string.library_rn_33eef0a69af81792
        "Artifact deleted" -> R.string.library_rn_d8b0c1af2cbad0b4
        "Artifacts" -> R.string.library_rn_817047065121ef0c
        "Artifacts are not available for this machine." -> R.string.library_rn_e3fcb9e22b8fd16d
        "Artifacts live on your machine" -> R.string.library_rn_a050f678e33cd9b5
        "Artifacts you open while connected stay readable here offline." -> R.string.library_rn_6f4688ccf252a697
        "Ask to change" -> R.string.library_rn_e8a964f0f4075d9d
        "Ask to forget" -> R.string.library_rn_bd6a35d33bac10f7
        "Ask to “remember for all bots” to save a shared note." -> R.string.library_rn_8f3f5c8b489d5c23
        "Ask {botName} to remember a standing rule." -> R.string.library_rn_ea97530c0bf20ad4
        "Back" -> R.string.library_rn_d894f6cb29f7a3ea
        "Back to all memory folders" -> R.string.library_rn_dfc1404fccbaa3c6
        "Back to artifacts" -> R.string.library_rn_409a463059e18e71
        "Back to memory list" -> R.string.library_rn_62cbf9043d61cf0c
        "Bots" -> R.string.library_rn_085f3d64c434cafd
        "Browse files" -> R.string.library_rn_f99900fbf35e23cf
        "Cached copy · {time}" -> R.string.library_rn_4383109d7f107536
        "Cancel" -> R.string.library_rn_00ad8aeed0a6c461
        "Chart" -> R.string.library_rn_2f5774fb9b8d2708
        "Clear search" -> R.string.library_rn_701964090d7b3438
        "Code" -> R.string.library_rn_58058320796d28f6
        "Concepts" -> R.string.library_rn_53825be0f4dd5a64
        "Conflict" -> R.string.library_rn_b15b490a6b93f51b
        "Conflicts" -> R.string.library_rn_de87ddcb250f05ce
        "Connect to {machine} to browse artifacts" -> R.string.library_rn_5dedfb4fd91527a4
        "Connect to {machine} to browse memory" -> R.string.library_rn_9b758e625011c0ff
        "Connect to {machine} to change pins." -> R.string.library_rn_a8cabf4a9f2b2b3f
        "Copy" -> R.string.library_rn_4d9a7f5bf6e64c38
        "Could not change the pin." -> R.string.library_rn_edb90f888300bc99
        "Could not change the star." -> R.string.library_rn_2795185bc3e5ea03
        "Could not copy text." -> R.string.library_rn_288fec09f90f552f
        "Could not delete artifact." -> R.string.library_rn_faf7125faaf18f27
        "Could not load artifacts" -> R.string.library_rn_7c85f2303cabdf18
        "Could not load host memory." -> R.string.library_rn_f51c66a658a2ab6e
        "Could not load memory" -> R.string.library_rn_167518b5b82d649c
        "Could not load memory files." -> R.string.library_rn_0a31c572c02cd411
        "Could not load versions." -> R.string.library_rn_6c726cffd28c555e
        "Could not open memory file." -> R.string.library_rn_c9698cac8e057bc9
        "Could not read memory file." -> R.string.library_rn_3d3c8a144a813f3e
        "Could not rename artifact." -> R.string.library_rn_05d88b843530ea3b
        "Could not restore this version." -> R.string.library_rn_cbc4749e9e342000
        "Could not save file." -> R.string.library_rn_a5898433f9ec13ae
        "Could not share artifact." -> R.string.library_rn_3944f2f72b73b444
        "Delete" -> R.string.library_rn_da49b8271b9dffa0
        "Delete {title} and its {count} versions?" -> R.string.library_rn_63824e3e2fd3c214
        "Discard" -> R.string.library_rn_bf5602410d695db3
        "Enter a title of 1 to 200 characters without control characters." -> R.string.library_rn_96f69e6559b831e3
        "External Sources" -> R.string.library_rn_429f6530daacc5a2
        "Files" -> R.string.library_rn_cba3e832ece50257
        "Files are not available for this machine." -> R.string.library_rn_5aec39a4f29af9f7
        "Fill message" -> R.string.library_rn_08a45c3604bb4bbc
        "Filter artifacts by title" -> R.string.library_rn_b10e0ade06466967
        "Filter library" -> R.string.library_rn_e1c705f72a9e64f9
        "Filter memory files" -> R.string.library_rn_77e91b75b4c4bb98
        "Filter projects by name or path" -> R.string.library_rn_f0a7952b06406d21
        "HTML" -> R.string.library_rn_8ee1c3cf1d0b5692
        "Hide replaced notes" -> R.string.library_rn_b2e5b53847468b52
        "Journal" -> R.string.library_rn_dcac798c85e5eb1f
        "Latest" -> R.string.library_rn_89c7a83e47e8cfcd
        "Library" -> R.string.library_rn_569571a2b12ca3fe
        "Library machine, {machine}. Double tap to change." -> R.string.library_rn_727c78648636b42c
        "Live" -> R.string.library_rn_425be7ecd878142d
        "Loading artifacts..." -> R.string.library_rn_607ae5734d30830f
        "Loading host memory..." -> R.string.library_rn_130c2f5c7580fd00
        "Loading notes…" -> R.string.library_rn_2f2aa5aeb3578eab
        "Machine is not connected." -> R.string.library_rn_732335dfdf7e7ef7
        "Machines" -> R.string.library_rn_7f99aaba0befc867
        "Markdown" -> R.string.library_rn_122398bf85e299f5
        "Me" -> R.string.library_rn_daf2d32015369cd8
        "Memories saved on {machine} in ~/.goat2/memory will appear here." -> R.string.library_rn_32f5b805bc37a878
        "Memory" -> R.string.library_rn_2f890e1e55af5ae5
        "Memory file was not found." -> R.string.library_rn_830837a9da9b58cb
        "Memory files in ~/.goat2/memory become available once this machine reconnects." -> R.string.library_rn_f938f53ce737dbd1
        "Memory is managed on {machine}" -> R.string.library_rn_d1c7b6e7d2c93bbb
        "Memory is not available for this machine." -> R.string.library_rn_a5d6d6aff21f8d40
        "Memory lives on your machine" -> R.string.library_rn_b5efd270578af6bd
        "Mermaid" -> R.string.library_rn_8aa92bd08b757f56
        "More" -> R.string.library_rn_bda5af471ef547e0
        "More than one note reads “{text}”, so this wording is kept here:" -> R.string.library_rn_ac80110a499d6b67
        "New wording" -> R.string.library_rn_30d95fc1f67d25c1
        "No artifacts yet" -> R.string.library_rn_c12982b3c2309769
        "No complete note fits in the newest 64 KB of memory.md." -> R.string.library_rn_5d60b606511f3218
        "No current notes." -> R.string.library_rn_b4a5c448f3def6e1
        "No machine" -> R.string.library_rn_399a6665fdabe90a
        "No matching artifacts" -> R.string.library_rn_30a74c4e841e4b7f
        "No matching folders" -> R.string.library_rn_a677b4931356c7fb
        "No matching memory files" -> R.string.library_rn_6cd0eea513018c02
        "No memory entries match \"{query}\"." -> R.string.library_rn_6027b0ed63689f5a
        "No memory files yet" -> R.string.library_rn_6ba5b1de35dad890
        "No notes yet" -> R.string.library_rn_540a4e91346c1781
        "No workspace" -> R.string.library_rn_92880fb0ef0889ec
        "No workspace folders match “{query}”." -> R.string.library_rn_4e2499cd51f09baa
        "No workspace folders yet" -> R.string.library_rn_01d5c5f7d2cf1017
        "Not available offline" -> R.string.library_rn_bc1c7d73f43746b6
        "Notes are unavailable while {botName} is offline." -> R.string.library_rn_5421e0c2951c79e1
        "Notes need a newer GOAT server." -> R.string.library_rn_825e89138d612163
        "Observed {date}" -> R.string.library_rn_1d4aadeb4a77268c
        "Open {title}" -> R.string.library_rn_ce591b4de647ecda
        "Opening artifact..." -> R.string.library_rn_568104f333ea9e15
        "Opening file..." -> R.string.library_rn_1d4c0ae44d9cb778
        "Pages, diagrams and reports your agents save on {machine} show up here." -> R.string.library_rn_ec3ec3ed0aaae81b
        "Pair a machine to browse files" -> R.string.library_rn_78d53cd4d2eb32e1
        "Pair a machine to read the pages, diagrams and reports your agents saved there." -> R.string.library_rn_e64bb3c15cedadda
        "Pair a machine to view workspace folders and machine memory." -> R.string.library_rn_cffa34c4e597c358
        "Pair machine" -> R.string.library_rn_54f2774b81174152
        "Pending" -> R.string.library_rn_353b08f4363dbb2c
        "People & Orgs" -> R.string.library_rn_604c0a3435c69c5a
        "Pin" -> R.string.library_rn_a10ff8b39e16d7f8
        "Pin this version" -> R.string.library_rn_fda93325059034e3
        "Pinned" -> R.string.library_rn_8cf699ae75fd8067
        "Playbooks" -> R.string.library_rn_b3d2d4efb06d6ad7
        "Preview" -> R.string.library_rn_bf0f37f53a4e2d62
        "Projects opened on {machine} will appear here." -> R.string.library_rn_3d3a532aca0660e7
        "Reading host memory files is unavailable on this connection." -> R.string.library_rn_1a6e1eb3c592fd8a
        "Recent" -> R.string.library_rn_9e1e806eda6f1f32
        "Refresh" -> R.string.library_rn_eaa6c91a05d95ce7
        "Refresh memory" -> R.string.library_rn_fc76edd6a70035d8
        "Remote memory browsing is not enabled on this host. Switch to Files to inspect workspace folders." -> R.string.library_rn_8ee5d3e6e86f2e60
        "Rename" -> R.string.library_rn_69ba5155e6e2ef95
        "Replaced by a later note" -> R.string.library_rn_90da6e873fc87564
        "Replaced by: “{text}”" -> R.string.library_rn_051e5b1f6777ab02
        "Replaced {date}" -> R.string.library_rn_44cd09a6a4a1cba2
        "Replaces: “{text}”" -> R.string.library_rn_c8c3795f886c2cc6
        "Restore" -> R.string.library_rn_90e19ab2fba5da15
        "Retry" -> R.string.library_rn_1c79d42e902ff431
        "Retry loading artifacts" -> R.string.library_rn_40b12a7caab66a34
        "Retry loading memory" -> R.string.library_rn_5f8c55383576483c
        "Retry opening memory file" -> R.string.library_rn_8cca4c13be5d306e
        "SVG" -> R.string.library_rn_020b89ddd68e2b83
        "Save" -> R.string.library_rn_762fcce45b65eea9
        "Save file" -> R.string.library_rn_031a43a745f3478a
        "Scan QR code" -> R.string.library_rn_36f32bd159bdc0d1
        "Scan pairing QR code" -> R.string.library_rn_c08e133553116463
        "Scan your desktop QR code to inspect workspace folders and files from your phone." -> R.string.library_rn_6808a1aa26da6220
        "Search artifacts" -> R.string.library_rn_a06bcf36fb37b91d
        "Search memory" -> R.string.library_rn_3cc30b3af2b72eb4
        "Search projects" -> R.string.library_rn_165511761be2855c
        "Share" -> R.string.library_rn_15d8ad64ebd578a1
        "Share text" -> R.string.library_rn_a4cf7ccbdfde1e39
        "Show replaced notes ({count})" -> R.string.library_rn_d295e8ca21981897
        "Sites" -> R.string.library_rn_0c60bd8e25a338fd
        "Source" -> R.string.library_rn_27dcae60ba950bd2
        "Source: {source}" -> R.string.library_rn_754384019b640542
        "Star" -> R.string.library_rn_cc2a5055e1c12ddf
        "Sync on" -> R.string.library_rn_2fd1dc283ba77f03
        "Tasks" -> R.string.library_rn_fae3639874428042
        "This artifact already has {max} pinned versions. Unpin one first." -> R.string.library_rn_8d2a4dea6af8935f
        "This artifact changed. Refresh and try again." -> R.string.library_rn_6800803bb0021e8d
        "This bot" -> R.string.library_rn_d1cce44e292a8a7b
        "This memory file is empty." -> R.string.library_rn_20312708ce064b93
        "This version was never opened on this phone. Connect to {machine} to read it." -> R.string.library_rn_79366120e7f8dfbf
        "Threads" -> R.string.library_rn_6d9bf91f0d4b7ba3
        "Try again" -> R.string.library_rn_fe8ed6127f1d8a28
        "Try again in a moment." -> R.string.library_rn_178c1f055cbd6eaf
        "Unpin" -> R.string.library_rn_876e7a8c229f3d07
        "Unpin this version" -> R.string.library_rn_88ff545490906a9c
        "Unstar" -> R.string.library_rn_eeb04c08211db952
        "Version {version}" -> R.string.library_rn_2b91127dff4ad62f
        "Version {version} · {change} · {date}" -> R.string.library_rn_bfc0605cc5744282
        "Versions" -> R.string.library_rn_dd543f8308228919
        "Waiting for connection…" -> R.string.library_rn_e5181944df63a9e9
        "Work & Projects" -> R.string.library_rn_b2627dccdc8786b7
        "v{version} of {count}" -> R.string.library_rn_b7a26fa42018a55c
        "{count} conflicts" -> R.string.library_rn_3124a91ed1ef6f7e
        "{count} files" -> R.string.library_rn_179ef651bab441c9
        "{count} memory files" -> R.string.library_rn_04b4bb600ed315d4
        "{max} versions are pinned, the most an artifact keeps. Unpin one to pin this one." -> R.string.library_rn_bf6c4cb6373f7ab2
        "“{text}” changed while you wrote. Your new wording:" -> R.string.library_rn_40e550b2e0295749
        "Search {botName}'s files" -> R.string.library_bot_856d81a3f9f6c0b3
        "Files are unavailable while {botName} is offline." -> R.string.library_bot_93330cfae2214487
        "Files {botName} saves will appear here." -> R.string.library_bot_caa31a94426870eb
        "Files every bot saved on this computer. They aren't kept apart per bot." -> R.string.library_bot_2ace85ed1f3c5564
        "Loading files…" -> R.string.library_bot_3603184704a873fc
        "No files yet" -> R.string.library_bot_65e18832d84eaf2e
        "Search files" -> R.string.library_bot_67e51fb7f3d0c0c0
        "No files of this kind yet." -> R.string.library_bot_d63a41f641d4916c
        "No files match “{query}”." -> R.string.library_bot_36ad9d62111a41c8
        "Showing the newest {count} files only. Older files aren't listed." -> R.string.library_bot_c56079978820c7bc
        "Show more ({count})" -> R.string.library_bot_30dd0bc6543823e5
        "Opening…" -> R.string.library_bot_33816562fde5450a
        "Could not open the share sheet. Try again." -> R.string.library_bot_0617dbb685a5e2ed
        "Today" -> R.string.library_bot_5717fb8ba7e64068
        "This week" -> R.string.library_bot_8a6702269eab1eef
        "Older" -> R.string.library_bot_610ae494b3c2c90d
        "Media" -> R.string.library_bot_613f8257a433cec4
        "Open {name}" -> R.string.library_bot_b1687c7b2b91e569
        "Close" -> R.string.library_bot_86d287aa1993a091
        "Image unavailable" -> R.string.library_bot_db6b3b2fddbb9c08
        else -> null
    }
    return if (resource == null) english else stringResource(resource)
}

/** Named placeholders follow RN safeGT without treating translations as format strings. */
@Composable
internal fun libraryFormat(english: String, vararg args: Pair<String, String>): String =
    args.fold(libraryText(english)) { value, (key, replacement) -> value.replace("{$key}", replacement) }
