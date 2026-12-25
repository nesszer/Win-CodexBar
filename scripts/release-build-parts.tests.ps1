#Requires -Version 5.1
<#
Checks for -BuildPart and -PartsDir in windows-release-build.ps1 and circleci-release-build.ps1.
Every outside tool (git, Rust, Node, pnpm, Inno Setup) is a small stand-in compiled here, so nothing real is built.
Run with: powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\release-build-parts.tests.ps1 [-BaselineBuilder <older windows-release-build.ps1>]
With -BaselineBuilder, a plain run is also compared with a plain run of that older script.
#>
param([string]$BaselineBuilder = '')

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$builder = Join-Path $PSScriptRoot 'windows-release-build.ps1'
$wrapper = Join-Path $PSScriptRoot 'circleci-release-build.ps1'
$sha = 'a1' * 20
$otherSha = 'b2' * 20
$work = Join-Path ([IO.Path]::GetTempPath()) ('relparts with space-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
$bin = Join-Path $work 'bin'
$fakes = Join-Path $work 'fakes'
$script:started = @()

function Assert-True([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw "Assertion failed: $Message" }
}

function Write-Pass([string]$Message) { Write-Host "PASS $Message" }

function New-Exe([string]$OutPath, [string]$Source, [string]$Kind) {
    $cs = Join-Path $work ([IO.Path]::GetFileName($OutPath) + '.cs')
    Set-Content -LiteralPath $cs -Value $Source -Encoding ASCII
    $output = & $csc /nologo "/target:$Kind" "/out:$OutPath" $cs
    Assert-True ($LASTEXITCODE -eq 0) "could not compile $OutPath $output"
}

# One stand-in acts by its own file name and logs: tool | working folder | target folder | RUSTFLAGS | arguments.
$toolSource = @'
using System;
using System.IO;
using System.Text.RegularExpressions;
using System.Threading;
public static class Tool {
  static string Env(string n) { return Environment.GetEnvironmentVariable(n) ?? ""; }
  static void Put(string from, string to) { Directory.CreateDirectory(Path.GetDirectoryName(to)); File.Copy(from, to, true); }
  static void Built(string profile, string fake, string exe, string pdb) {
    string dir = Path.Combine(Env("CARGO_TARGET_DIR"), Env("CARGO_BUILD_TARGET"), profile);
    Put(Path.Combine(Env("STUB_FAKES"), fake), Path.Combine(dir, exe));
    File.WriteAllText(Path.Combine(dir, pdb), "pdb");
    Console.WriteLine("built " + exe);
  }
  static string Arg(string[] args, string prefix) {
    foreach (string a in args) if (a.StartsWith(prefix)) return a.Substring(prefix.Length);
    return "";
  }
  public static int Main(string[] args) {
    string tool = Path.GetFileNameWithoutExtension(System.Reflection.Assembly.GetExecutingAssembly().Location).ToLowerInvariant();
    string all = string.Join(" ", args);
    string cwd = Directory.GetCurrentDirectory();
    string line = tool + "|" + cwd + "|" + Env("CARGO_TARGET_DIR") + "|" + Env("RUSTFLAGS") + "|" + all + "\r\n";
    for (int i = 0; ; i++) {
      try { File.AppendAllText(Env("STUB_LOG"), line); break; }
      catch (IOException) { if (i > 200) throw; Thread.Sleep(10); }
    }
    if (tool == "git") {
      if (args[0] == "clone") {
        string repo = Env("STUB_REPO"), dest = args[args.Length - 1];
        Directory.CreateDirectory(Path.Combine(dest, ".git"));
        foreach (string f in Directory.GetFiles(Path.Combine(repo, "scripts"), "*.ps1")) Put(f, Path.Combine(dest, "scripts", Path.GetFileName(f)));
        foreach (string f in new[] { @"rust\app\Cargo.toml", @"rust\installer\codexbar.iss", @"apps\desktop-tauri\package.json" }) Put(Path.Combine(repo, f), Path.Combine(dest, f));
      }
      if (args[0] == "rev-parse") Console.WriteLine(Env("STUB_SHA"));
    } else if (tool == "rustup") {
      if (all.StartsWith("target list")) Console.WriteLine("x86_64-pc-windows-msvc");
    } else if (tool == "node") {
      Console.WriteLine("v24.22.1");
    } else if (tool == "pnpm") {
      if (all == "--version") Console.WriteLine(Regex.Match(File.ReadAllText("package.json"), "pnpm@([0-9.]+)").Groups[1].Value);
      if (all.StartsWith("exec tauri build")) {
        Directory.CreateDirectory("dist");
        Built("release", "tauri.exe", "codexbar-desktop-tauri.exe", "codexbar_desktop_tauri.pdb");
      }
    } else if (tool == "cargo") {
      if (all.Contains("codexbar-desktop-gpui")) Built("release-gpui", "gpui.exe", "codexbar-desktop-gpui.exe", "codexbar_desktop_gpui.pdb");
      else if (all.Contains("--bin codexbar")) Built("release", "cli.exe", "codexbar.exe", "codexbar.pdb");
    } else if (tool == "iscc") {
      File.WriteAllText(Path.Combine(Arg(args, "/DOutputDir="), Arg(args, "/DOutputBaseFilename=") + ".exe"), "installer");
    }
    return 0;
  }
}
'@

# Starts a script in its own process with its own profile folder, work folder and command log.
function Start-Run([string]$Name, [string]$Script, [string[]]$Arguments, [string]$WorkRoot = '', [bool]$Sentry = $true) {
    $dir = Join-Path $work $Name
    foreach ($sub in @('profile', 'roaming', 'local')) { New-Item -ItemType Directory -Force -Path (Join-Path $dir $sub) | Out-Null }
    if (-not $WorkRoot) { $WorkRoot = Join-Path $dir 'root' }
    $run = [pscustomobject]@{
        Name = $Name; Dir = $dir; Root = $WorkRoot; Log = (Join-Path $dir 'commands.log')
        Out = (Join-Path $dir 'out.txt'); Err = (Join-Path $dir 'err.txt'); Process = $null
    }
    $values = @{
        USERPROFILE = (Join-Path $dir 'profile'); APPDATA = (Join-Path $dir 'roaming'); LOCALAPPDATA = (Join-Path $dir 'local')
        STUB_LOG = $run.Log; STUB_REPO = $repo; STUB_FAKES = $fakes; STUB_SHA = $sha
        PATH = "$bin;$env:SystemRoot\System32;$env:SystemRoot;$env:SystemRoot\System32\WindowsPowerShell\v1.0"
        CI = 'true'; CARGO_HOME = ''; CARGO_BUILD_TARGET = ''; CARGO_TARGET_DIR = ''; RUSTFLAGS = ''; PNPM_HOME = ''
        SENTRY_AUTH_TOKEN = $(if ($Sentry) { 'fake-token' } else { '' })
        SENTRY_ORG = $(if ($Sentry) { 'org' } else { '' }); SENTRY_DESKTOP_PROJECT = $(if ($Sentry) { 'desktop' } else { '' })
    }
    if ($Script -ne $wrapper) {
        $deps = Join-Path $WorkRoot 'cache\installer-deps'
        New-Item -ItemType Directory -Force -Path $deps | Out-Null
        # Any file signed by Microsoft stands in for the WebView2 installer, so nothing is downloaded.
        Copy-Item -LiteralPath $csc -Destination (Join-Path $deps 'MicrosoftEdgeWebview2Setup.exe') -Force
        $Arguments = @('-Ref', $sha, '-WorkRoot', $WorkRoot, '-SkipVelopack') + $Arguments
    }
    # Start-Process joins its arguments with spaces and adds no quotes itself.
    $commandLine = @(@('-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', $Script) + $Arguments | ForEach-Object { if ($_ -match '\s') { "`"$_`"" } else { $_ } })
    $saved = @{}
    foreach ($key in $values.Keys) { $saved[$key] = [Environment]::GetEnvironmentVariable($key); [Environment]::SetEnvironmentVariable($key, $values[$key]) }
    try {
        $run.Process = Start-Process -FilePath "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -NoNewWindow -PassThru -WorkingDirectory $work -RedirectStandardOutput $run.Out -RedirectStandardError $run.Err -ArgumentList $commandLine
        $null = $run.Process.Handle
    } finally {
        foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key, $saved[$key]) }
    }
    $script:started += $run.Process
    return $run
}

function Wait-Run($Run) {
    if (-not $Run.Process.WaitForExit(80000)) { throw "$($Run.Name) did not finish in 80 seconds" }
    $Run.Process.WaitForExit()
    return $Run.Process.ExitCode
}

function Assert-Succeeded($Run) {
    $code = Wait-Run $Run
    if ($code -ne 0) {
        Get-Content -LiteralPath $Run.Out, $Run.Err -Tail 25 | ForEach-Object { Write-Host "  $_" }
        throw "Assertion failed: $($Run.Name) exits 0 (got $code)"
    }
}

function Get-Commands($Run) {
    if (-not (Test-Path -LiteralPath $Run.Log)) { return @() }
    return @(Get-Content -LiteralPath $Run.Log | ForEach-Object { $_.Replace($Run.Root, '<root>') } | Sort-Object)
}

function Get-CommandCount($Run, [string]$Pattern) { return @(Get-Commands $Run | Where-Object { $_ -match $Pattern }).Count }

# Installer, zips and checksums only: logs do not count as release files.
function Get-ReleaseFiles($Run) {
    $found = @()
    foreach ($sub in @('assets', 'cache\installer')) {
        $path = Join-Path $Run.Root $sub
        if (Test-Path -LiteralPath $path) { $found += @(Get-ChildItem -LiteralPath $path -Recurse -File | Where-Object { $_.Extension -ne '.log' } | ForEach-Object { "$sub\$($_.Name)" }) }
    }
    return @($found | Sort-Object)
}

function Get-Sha([string]$Path) { return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

$tauriBuild = '^pnpm\|.*\|exec tauri build '
$gpuiBuild = '^cargo\|.*-p codexbar-desktop-gpui '
$cliBuild = '^cargo\|.*--bin codexbar$'
$upload = '^pnpm\|.*sentry-cli debug-files upload org/desktop '
$install = '^pnpm\|.*\|install '
$partSpecs = @(
    @{ Part = 'Tauri'; Exe = 'codexbar-legacy.exe'; Fake = 'tauri.exe'; Counts = @(1, 0, 0, 1, 1) },
    @{ Part = 'Gpui'; Exe = 'codexbar.exe'; Fake = 'gpui.exe'; Counts = @(0, 1, 0, 1, 1) },
    @{ Part = 'Cli'; Exe = 'codexbar-cli.exe'; Fake = 'cli.exe'; Counts = @(0, 0, 1, 0, 0) }
)

$failed = $false
try {
    New-Item -ItemType Directory -Force -Path $bin, $fakes | Out-Null
    $csc = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
    Assert-True (Test-Path -LiteralPath $csc) 'the .NET Framework C# compiler is present'
    New-Exe (Join-Path $bin 'git.exe') $toolSource 'exe'
    # The last four are the rustup proxies that the builder would otherwise copy itself.
    foreach ($name in @('rustup', 'cargo', 'rustc', 'node', 'pnpm', 'ISCC', 'rustfmt', 'clippy-driver', 'rls', 'rust-analyzer')) {
        Copy-Item -LiteralPath (Join-Path $bin 'git.exe') -Destination (Join-Path $bin "$name.exe")
    }
    New-Exe (Join-Path $fakes 'tauri.exe') 'public static class TauriApp { public static void Main() { } }' 'winexe'
    New-Exe (Join-Path $fakes 'gpui.exe') 'public static class GpuiApp { public static void Main() { } }' 'winexe'
    New-Exe (Join-Path $fakes 'cli.exe') 'public static class Cli { public static void Main() { System.Console.WriteLine("Usage: codexbar diagnose"); } }' 'exe'

    # Wrong switches stop before any tool runs.
    $parts = Join-Path $work 'parts'
    $noDir = Start-Run 'no-parts-dir' $builder @('-BuildPart', 'Cli')
    $noPart = Start-Run 'no-build-part' $builder @('-PartsDir', $parts)
    $unknown = Start-Run 'unknown-part' $builder @('-BuildPart', 'Bogus', '-PartsDir', $parts)

    $insideRoot = Join-Path $work 'inside-root'
    $inside = @('source', 'assets' | ForEach-Object { Start-Run "parts-in-$_" $builder @('-BuildPart', 'Cli', '-PartsDir', (Join-Path $insideRoot "$_\parts")) $insideRoot })
    # The same through a junction, once on the parts side and once on the work folder side.
    $partsLink = Join-Path $work 'parts-link'
    $rootLink = Join-Path $work 'root-link'
    New-Item -ItemType Directory -Force -Path (Join-Path $insideRoot 'source') | Out-Null
    New-Item -ItemType Junction -Path $partsLink -Target (Join-Path $insideRoot 'source') | Out-Null
    New-Item -ItemType Junction -Path $rootLink -Target $insideRoot | Out-Null
    $inside += Start-Run 'parts-behind-junction' $builder @('-BuildPart', 'Cli', '-PartsDir', (Join-Path $partsLink 'parts')) $insideRoot
    $inside += Start-Run 'work-folder-behind-junction' $builder @('-BuildPart', 'Cli', '-PartsDir', (Join-Path $insideRoot 'source\parts')) $rootLink
    # The source folder is itself a junction to a checkout elsewhere: the parts path through it, and the same place directly.
    $linkedRoot = Join-Path $work 'linked-root'
    $checkout = Join-Path $work 'checkout'
    New-Item -ItemType Directory -Force -Path $linkedRoot, $checkout | Out-Null
    New-Item -ItemType Junction -Path (Join-Path $linkedRoot 'source') -Target $checkout | Out-Null
    $inside += Start-Run 'parts-through-linked-source' $builder @('-BuildPart', 'Cli', '-PartsDir', (Join-Path $linkedRoot 'source\parts')) $linkedRoot
    $inside += Start-Run 'parts-in-linked-checkout' $builder @('-BuildPart', 'Cli', '-PartsDir', (Join-Path $checkout 'parts')) $linkedRoot

    # The builder waits in 30 second steps, so all builds run side by side.
    $plain = Start-Run 'plain' $builder @()
    $baseline = $null
    if ($BaselineBuilder) { $baseline = Start-Run 'baseline' $BaselineBuilder @() }
    $partRuns = @{}
    foreach ($spec in $partSpecs) {
        $partRuns[$spec.Part] = Start-Run "part-$($spec.Part)" $builder @('-BuildPart', $spec.Part, '-PartsDir', $parts) '' ($spec.Part -ne 'Cli')
    }

    foreach ($run in @($noDir, $noPart, $unknown) + $inside) {
        Assert-True ((Wait-Run $run) -ne 0) "$($run.Name) is refused"
        Assert-True (@(Get-Commands $run).Count -eq 0) "$($run.Name) runs no tool"
        Write-Pass "$($run.Name) is refused before any tool runs"
    }

    foreach ($run in $inside) { Assert-True (@(Get-Content -LiteralPath $run.Out, $run.Err | Where-Object { $_ -match 'must be outside the work folder' }).Count -gt 0) "$($run.Name) names the reason" }

    if ($baseline) {
        Assert-Succeeded $baseline
        Assert-Succeeded $plain
        $difference = @(Compare-Object (Get-Commands $baseline) (Get-Commands $plain))
        Assert-True ($difference.Count -eq 0) "a plain run gives the same commands as before: $($difference | Out-String)"
        Assert-True (((Get-ReleaseFiles $baseline) -join ';') -ceq ((Get-ReleaseFiles $plain) -join ';')) 'a plain run makes the same files as before'
        Write-Pass 'a plain run gives the same commands and files as the baseline'
    }
    Assert-Succeeded $plain
    $plainCounts = @($tauriBuild, $gpuiBuild, $cliBuild, $upload, $install | ForEach-Object { Get-CommandCount $plain $_ }) -join ','
    Assert-True ($plainCounts -eq '1,1,1,2,1') "a plain run builds all three and uploads twice (got $plainCounts)"
    $plainFiles = Get-ReleaseFiles $plain
    Assert-True ($plainFiles.Count -ge 9) "a plain run makes the installer, zips and checksums (got $($plainFiles -join ', '))"
    Write-Pass 'a plain run builds and packages all three programs'

    foreach ($spec in $partSpecs) {
        $run = $partRuns[$spec.Part]
        Assert-Succeeded $run
        $counts = @($tauriBuild, $gpuiBuild, $cliBuild, $upload, $install | ForEach-Object { Get-CommandCount $run $_ }) -join ','
        Assert-True ($counts -eq ($spec.Counts -join ',')) "$($spec.Part) runs only its own build and upload (tauri,gpui,cli,upload,install = $counts)"
        Assert-True (@(Get-ReleaseFiles $run).Count -eq 0 -and (Get-CommandCount $run '^iscc\|') -eq 0) "$($spec.Part) makes no release file"
        $name = $spec.Part.ToLowerInvariant()
        $folder = Join-Path $parts $name
        $record = Get-Content -Raw -LiteralPath (Join-Path $folder 'part.json') | ConvertFrom-Json
        $hash = Get-Sha (Join-Path $folder $spec.Exe)
        Assert-True ($hash -eq (Get-Sha (Join-Path $fakes $spec.Fake))) "$name stores the exe that was built"
        Assert-True ($record.part -ceq $name -and $record.commit -ceq $sha -and $record.exe -ceq $spec.Exe -and $record.sha256 -ceq $hash) "$name record has the part, commit, exe and SHA-256"
        foreach ($log in @("$name-build.log", "$name-build.err.log")) { Assert-True (Test-Path -LiteralPath (Join-Path $folder $log)) "$name keeps $log" }
        Write-Pass "$($spec.Part) builds and stores only its own program"
    }

    # Packaging: one good run, and four damaged copies of the parts.
    $damage = [ordered]@{
        'missing-exe' = { param($d) Remove-Item -LiteralPath (Join-Path $d 'gpui\codexbar.exe') }
        'missing-record' = { param($d) Remove-Item -LiteralPath (Join-Path $d 'cli\part.json') }
        'other-commit' = { param($d) $f = Join-Path $d 'tauri\part.json'; (Get-Content -Raw -LiteralPath $f).Replace($sha, $otherSha) | Set-Content -LiteralPath $f -Encoding ASCII }
        'changed-exe' = { param($d) $s = [IO.File]::Open((Join-Path $d 'gpui\codexbar.exe'), 'Append'); $s.WriteByte(1); $s.Dispose() }
    }
    # The plain run's work folder still holds good exes: they must not stand in for the missing part.
    foreach ($sub in @('assets', 'cache\installer')) { Remove-Item -LiteralPath (Join-Path $plain.Root $sub) -Recurse -Force }
    $package = Start-Run 'package' $builder @('-BuildPart', 'Package', '-PartsDir', $parts) '' $false
    $refused = @()
    foreach ($case in $damage.Keys) {
        $copy = Join-Path $work "parts-$case"
        Copy-Item -LiteralPath $parts -Destination $copy -Recurse
        & $damage[$case] $copy
        $root = $(if ($case -eq 'missing-exe') { $plain.Root } else { '' })
        $refused += Start-Run "package-$case" $builder @('-BuildPart', 'Package', '-PartsDir', $copy) $root $false
    }

    # The wrapper gets fake inner scripts that only log their arguments.
    $fakeRepo = Join-Path $work 'fake-repo'
    New-Item -ItemType Directory -Force -Path (Join-Path $fakeRepo 'scripts') | Out-Null
    foreach ($inner in @('release-doctor', 'windows-release-build', 'emit-release-manifest')) {
        $body = "Add-Content -LiteralPath `$env:STUB_LOG -Value ('$inner ' + (`$args -join ' '))"
        if ($inner -eq 'windows-release-build') {
            $body += "; `$a = Join-Path `$args[[array]::IndexOf(`$args, '-WorkRoot') + 1] 'assets'; New-Item -ItemType Directory -Force `$a | Out-Null; Set-Content (Join-Path `$a 'cli-build.log') 'log'; if (`$args -contains 'Cli') { exit 7 }"
        }
        Set-Content -LiteralPath (Join-Path $fakeRepo "scripts\$inner.ps1") -Value $body -Encoding ASCII
    }
    $wrapperRuns = @{}
    foreach ($part in @('All', 'Tauri', 'Cli', 'Package')) {
        $out = Join-Path $work "wrapper-out-$part"
        $arguments = @('-Tag', 'v1.2.3', '-Sha', $sha, '-RepoRoot', $fakeRepo, '-OutputDir', $out)
        if ($part -ne 'All') { $arguments += @('-BuildPart', $part, '-PartsDir', $parts) }
        $wrapperRuns[$part] = Start-Run "wrapper-$part" $wrapper $arguments
    }
    $nestedOut = Join-Path $work 'nested-out'
    Copy-Item -LiteralPath $parts -Destination (Join-Path (New-Item -ItemType Directory -Path $nestedOut).FullName 'parts') -Recurse
    $nested = Start-Run 'wrapper-nested' $wrapper @('-Tag', 'v1.2.3', '-Sha', $sha, '-RepoRoot', $fakeRepo, '-OutputDir', $nestedOut, '-BuildPart', 'Package', '-PartsDir', (Join-Path $nestedOut 'parts'))
    # The parts folder in the output folder is a junction, named directly and through a second junction.
    $storedParts = Join-Path $work 'stored-parts'
    Copy-Item -LiteralPath $parts -Destination $storedParts -Recurse
    $linkedOut = Join-Path $work 'linked-out'
    $outLink = Join-Path $work 'out-link'
    New-Item -ItemType Directory -Path $linkedOut | Out-Null
    New-Item -ItemType Junction -Path (Join-Path $linkedOut 'parts') -Target $storedParts | Out-Null
    New-Item -ItemType Junction -Path $outLink -Target $linkedOut | Out-Null
    $linked = @($linkedOut, $outLink | ForEach-Object { Start-Run "wrapper-$(Split-Path -Leaf $_)" $wrapper @('-Tag', 'v1.2.3', '-Sha', $sha, '-RepoRoot', $fakeRepo, '-OutputDir', $linkedOut, '-BuildPart', 'Package', '-PartsDir', (Join-Path $_ 'parts')) })

    # The wrapper's own work folder is cb\release in the profile, and its cleanup deletes assets there.
    $managedParts = Join-Path $work 'wrapper-managed\profile\cb\release\assets\parts'
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $managedParts) | Out-Null
    Copy-Item -LiteralPath $parts -Destination $managedParts -Recurse
    $managed = Start-Run 'wrapper-managed' $wrapper @('-Tag', 'v1.2.3', '-Sha', $sha, '-RepoRoot', $fakeRepo, '-OutputDir', (Join-Path $work 'managed-out'), '-BuildPart', 'Package', '-PartsDir', $managedParts)

    Assert-Succeeded $package
    Assert-True ((Get-CommandCount $package "$tauriBuild|$gpuiBuild|$cliBuild|$upload|$install") -eq 0) 'packaging builds, installs and uploads nothing'
    Assert-True ((@(Get-ReleaseFiles $package) -join ';') -ceq ($plainFiles -join ';')) 'packaging makes the same files as a plain run'
    foreach ($log in @('tauri', 'gpui', 'cli')) { Assert-True (Test-Path -LiteralPath (Join-Path $package.Root "assets\$log-build.log")) "packaging keeps $log-build.log" }
    $unzipped = Join-Path $work 'unzipped'
    Get-ChildItem -LiteralPath (Join-Path $package.Root 'assets') -Filter '*.zip' | ForEach-Object { Expand-Archive -LiteralPath $_.FullName -DestinationPath $unzipped -Force }
    foreach ($spec in $partSpecs) {
        Assert-True ((Get-Sha (Join-Path $unzipped $spec.Exe)) -eq (Get-Sha (Join-Path $fakes $spec.Fake))) "the zips hold the stored $($spec.Exe)"
    }
    Write-Pass 'packaging makes the same release files from the three stored parts'

    foreach ($run in $refused) {
        Assert-True ((Wait-Run $run) -ne 0) "$($run.Name) is refused"
        Assert-True (@(Get-ReleaseFiles $run).Count -eq 0 -and (Get-CommandCount $run '^iscc\|') -eq 0) "$($run.Name) makes no release file"
        Write-Pass "$($run.Name) is refused and makes no release file"
    }

    foreach ($part in @('All', 'Tauri', 'Package')) { Assert-Succeeded $wrapperRuns[$part] }
    Assert-True ((Wait-Run $wrapperRuns['Cli']) -ne 0) 'the wrapper fails when its build fails'
    foreach ($part in $wrapperRuns.Keys) {
        $lines = @(Get-Content -LiteralPath $wrapperRuns[$part].Log)
        $buildLine = @($lines | Where-Object { $_ -like 'windows-release-build *' })
        Assert-True ($buildLine.Count -eq 1 -and $buildLine[0] -match '-SkipVelopack') "the wrapper runs one build for $part"
        $wanted = $(if ($part -eq 'All') { $buildLine[0] -notmatch '-BuildPart|-PartsDir' } else { $buildLine[0].Contains("-BuildPart $part -PartsDir $parts") })
        Assert-True $wanted "the wrapper passes the right part switches for $part (got $($buildLine[0]))"
        $manifests = @($lines | Where-Object { $_ -like 'emit-release-manifest *' }).Count
        Assert-True ($manifests -eq [int]($part -in @('All', 'Package'))) "the wrapper writes a manifest only for All and Package ($part)"
    }
    Assert-True (Test-Path -LiteralPath (Join-Path $work 'wrapper-out-Cli\cli-build.log')) 'a failed part keeps its build log'
    Write-Pass 'the wrapper passes the part switches, and a failed part keeps its log'

    foreach ($case in @(@($nested, (Join-Path $nestedOut 'parts'), 'output'), @($linked[0], (Join-Path $linkedOut 'parts'), 'output (junction)'), @($linked[1], (Join-Path $linkedOut 'parts'), 'output (two junctions)'), @($managed, $managedParts, 'work'))) {
        $run, $kept, $folder = $case
        Assert-True ((Wait-Run $run) -ne 0) "a parts folder inside the $folder folder is refused"
        foreach ($spec in $partSpecs) { Assert-True (Test-Path -LiteralPath (Join-Path $kept "$($spec.Part)\$($spec.Exe)")) "the run refused for its $folder folder leaves the parts alone" }
        Assert-True (-not (Test-Path -LiteralPath $run.Log)) "the run refused for its $folder folder starts nothing"
        Write-Pass "the wrapper refuses a parts folder inside its $folder folder"
    }
} catch {
    $failed = $true
    Write-Host "FAIL $($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))"
} finally {
    foreach ($process in $script:started) { if (-not $process.HasExited) { try { $process.Kill() } catch { } } }
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
if ($failed) { exit 1 }
Write-Host 'Release build part tests passed.'
exit 0
