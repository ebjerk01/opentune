package org.opentune.app

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import org.opentune.ffi.FindingLevel
import org.opentune.ffi.PrecheckReport
import org.opentune.ffi.WizardFinding

// ---------------------------------------------------------------------------
// Guided task: Check a .bin before you flash (offline, READ-ONLY)
//
// Pick a file -> identify -> checksum verify -> verdict. Every word a step
// shows comes from the shared Rust wizard logic (`opentune_wizard::guided`,
// through `org.opentune.ffi.precheck`), the same text the native desktop app
// shows. Nothing here corrects or writes the file. The car-facing "Check my
// car" wizard is not on Android: it needs an adapter transport (AND-02).
// ---------------------------------------------------------------------------

/** The step titles before the first check has run (the report carries them after). */
private val PRECHECK_STEPS = listOf("Choose the file", "Identify", "Checksums", "Verdict")

@Composable
fun WizardScreen(vm: AppViewModel) {
    val picker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument(),
    ) { uri -> uri?.let { vm.pickPrecheckFile(it) } }
    val report = vm.precheckReport
    val steps = report?.steps ?: PRECHECK_STEPS
    val at = vm.precheckSteps

    Column(
        Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            report?.title ?: "Check a .bin before you flash",
            style = MaterialTheme.typography.titleLarge,
        )
        Text(
            "Identify a file, verify its checksums and get a plain-language verdict " +
                "before it goes near a car. Read-only: the file is not changed.",
            style = MaterialTheme.typography.bodyMedium,
        )
        StepBar(steps, at) { vm.goToPrecheckStep(it) }

        when (at.current) {
            0 -> ChooseStep(vm, onPick = { picker.launch(arrayOf("*/*")) })
            1 -> report?.let { IdentifyStep(it) }
            2 -> report?.let { ChecksumStep(it) }
            else -> report?.let { VerdictStep(it) }
        }

        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            OutlinedButton(
                onClick = { vm.goToPrecheckStep(at.current - 1) },
                enabled = at.current > 0,
            ) { Text("Back") }
            Spacer(Modifier.weight(1f))
            if (at.current in 1 until steps.size - 1) {
                Button(onClick = { vm.nextPrecheckStep() }) { Text("Next") }
            }
        }
    }
}

@Composable
private fun StepBar(steps: List<String>, at: WizardSteps, onGo: (Int) -> Unit) {
    Row(
        Modifier.horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        steps.forEachIndexed { i, title ->
            FilterChip(
                selected = at.current == i,
                onClick = { onGo(i) },
                enabled = at.reachable(i),
                label = { Text("${i + 1}. $title") },
            )
        }
    }
}

@Composable
private fun StepCard(title: String, content: @Composable () -> Unit) {
    Card(elevation = CardDefaults.cardElevation(defaultElevation = 2.dp)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            content()
        }
    }
}

@Composable
private fun Fact(key: String, value: String?) {
    Row(Modifier.fillMaxWidth()) {
        Text(key, Modifier.width(110.dp), style = MaterialTheme.typography.labelLarge)
        Text(value ?: "—", style = MaterialTheme.typography.bodyMedium)
    }
}

@Composable
private fun levelColor(level: FindingLevel): Color = when (level) {
    FindingLevel.OK -> Color(0xFF2E7D32)
    FindingLevel.INFO -> MaterialTheme.colorScheme.secondary
    FindingLevel.WARN -> MaterialTheme.colorScheme.tertiary
    FindingLevel.BAD -> MaterialTheme.colorScheme.error
}

@Composable
private fun LevelPill(level: FindingLevel, word: String) {
    Surface(
        color = levelColor(level),
        contentColor = Color.White,
        shape = RoundedCornerShape(50),
    ) {
        Text(
            word,
            Modifier.padding(horizontal = 10.dp, vertical = 2.dp),
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.Bold,
        )
    }
}

@Composable
private fun Findings(items: List<WizardFinding>) {
    items.forEach { f ->
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                LevelPill(f.level, f.word)
                Text(f.title, style = MaterialTheme.typography.titleSmall)
            }
            Text(f.text, style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable
private fun ChooseStep(vm: AppViewModel, onPick: () -> Unit) {
    StepCard("Choose the file") {
        Text(
            "Pick the .bin you intend to flash. It is copied into the app's private " +
                "storage and only read; the picked file itself is never modified.",
            style = MaterialTheme.typography.bodyMedium,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = onPick) { Text("Pick a file…") }
            OutlinedButton(
                onClick = { vm.useOpenedImageForPrecheck() },
                enabled = vm.imagePath != null,
            ) { Text("Use the opened image") }
        }
        vm.precheckFile?.let { info ->
            Fact("File", info.name)
            Fact("Size", "${info.size} bytes")
        }
        OutlinedTextField(
            value = vm.precheckLabel,
            onValueChange = { vm.updatePrecheckLabel(it) },
            label = { Text("Number on the ECU label (optional)") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        Text(
            "A part or software number from the sticker on the ECU. It is compared " +
                "with the identity inside the file.",
            style = MaterialTheme.typography.bodySmall,
        )
        Button(
            onClick = { vm.runPrecheck() },
            enabled = vm.precheckFile != null && !vm.busy,
        ) { Text("Check this file") }
    }
}

@Composable
private fun IdentifyStep(r: PrecheckReport) {
    StepCard("Identify") {
        Fact("File", r.name)
        Fact("Family", r.family + (r.confidence?.let { " ($it confidence)" } ?: ""))
        Fact("Part number", r.part)
        Fact("Definition", r.definition)
        Findings(r.identify)
    }
}

@Composable
private fun ChecksumStep(r: PrecheckReport) {
    StepCard("Checksums") {
        r.checksum?.let { c ->
            Fact("Algorithm", c.algo)
            if (c.error == null) Fact("Blocks OK", "${c.ok} of ${c.total}")
        }
        Findings(r.checksums)
    }
}

@Composable
private fun VerdictStep(r: PrecheckReport) {
    val clipboard = LocalClipboardManager.current
    StepCard("Verdict") {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            LevelPill(r.level, r.levelWord)
            Text(r.headline, style = MaterialTheme.typography.titleSmall)
        }
        Findings(r.identify + r.checksums)
        Text(r.disclaimer, style = MaterialTheme.typography.bodySmall)
        OutlinedButton(onClick = { clipboard.setText(AnnotatedString(r.summaryMarkdown)) }) {
            Text("Copy summary")
        }
    }
}
