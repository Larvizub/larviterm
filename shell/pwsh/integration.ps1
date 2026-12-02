# Larviterm: marca prompts y comandos (OSC 133) para dibujar bloques, y avisa
# de la carpeta actual (OSC 7). Vale para PowerShell 7 y Windows PowerShell 5.1.
if ($Global:__LarvitermLoaded) { return }
$Global:__LarvitermLoaded = $true
$Global:__LarvitermRunning = $false
$Global:__LarvitermPrompt = $function:prompt

function Global:__LarvitermOsc([string]$body) {
    "$([char]0x1b)]$body$([char]7)"
}

function Global:prompt {
    # Lo primero: el resultado de la última orden.
    $ok = $global:?
    $code = $global:LASTEXITCODE
    $out = ''
    if ($Global:__LarvitermRunning) {
        $status = if ($ok) { 0 } elseif ($code -is [int] -and $code -ne 0) { $code } else { 1 }
        $out += __LarvitermOsc "133;D;$status"
        $Global:__LarvitermRunning = $false
    } else {
        $out += __LarvitermOsc '133;D'
    }
    $loc = $executionContext.SessionState.Path.CurrentLocation
    if ($loc.Provider.Name -eq 'FileSystem' -and -not $loc.ProviderPath.StartsWith('\\')) {
        $path = $loc.ProviderPath.Replace('%', '%25').Replace('\', '/')
        $out += __LarvitermOsc "7;file://$env:COMPUTERNAME/$path"
    }
    # El prompt del usuario (o de su tema) sigue igual, entre las marcas.
    $global:LASTEXITCODE = $code
    $text = if ($Global:__LarvitermPrompt) { (& $Global:__LarvitermPrompt) -join '' } else { "PS $($loc.Path)> " }
    $global:LASTEXITCODE = $code
    $out + (__LarvitermOsc '133;A') + $text + (__LarvitermOsc '133;B')
}

# La orden que se va a ejecutar, en hexadecimal, y el inicio de su salida.
if (Get-Command PSConsoleHostReadLine -CommandType Function -ErrorAction Ignore) {
    $Global:__LarvitermReadLine = $function:PSConsoleHostReadLine
    function Global:PSConsoleHostReadLine {
        $line = $Global:__LarvitermReadLine.Invoke()
        $text = ($line -join "`n")
        if ($text.Trim()) {
            $bytes = [Text.Encoding]::UTF8.GetBytes($text)
            if ($bytes.Length -gt 2048) { $bytes = $bytes[0..2047] }
            $hex = -join ($bytes | ForEach-Object { $_.ToString('x2') })
            $Global:__LarvitermRunning = $true
            [Console]::Write((__LarvitermOsc "6973;cmd;$hex") + (__LarvitermOsc '133;C'))
        }
        $line
    }
}

# Añade a `claude` la línea de estado con la que Larviterm conoce tus límites.
# Solo en esta terminal y solo si nada más la define.
if ($env:LARVITERM_CLAUDE_SETTINGS -and -not (Get-Command claude -CommandType Function, Alias -ErrorAction Ignore)) {
    $Global:__LarvitermClaude = Get-Command claude -CommandType Application -ErrorAction Ignore | Select-Object -First 1
    if ($Global:__LarvitermClaude) {
        function Global:claude {
            $extra = @()
            $first = if ($args.Count) { [string]$args[0] } else { '' }
            $own = Select-String -Quiet -SimpleMatch '"statusLine"' -ErrorAction Ignore `
                -Path .claude/settings.json, .claude/settings.local.json
            # Sin argumentos, con opciones o con una petición: no en subcomandos.
            if ((Test-Path -LiteralPath $env:LARVITERM_CLAUDE_SETTINGS) -and
                ($args.Count -eq 0 -or $first.StartsWith('-') -or $first.Contains(' ')) -and
                -not ($args | Where-Object { "$_" -like '--settings*' }) -and -not $own) {
                $extra = @('--settings', $env:LARVITERM_CLAUDE_SETTINGS)
            }
            if ($MyInvocation.ExpectingInput) {
                $input | & $Global:__LarvitermClaude.Source @extra @args
            } else {
                & $Global:__LarvitermClaude.Source @extra @args
            }
        }
    }
}
