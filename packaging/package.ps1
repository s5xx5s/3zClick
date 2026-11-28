# Tests and builds 3zClick, assembles dist\3zClick\ and zips it as dist\3zClick-<version>-x64.zip.
#   .\packaging\package.ps1 -Version v1.0.0
param(
  [Parameter(Mandatory)] [string] $Version,
  [switch] $SkipTests
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

# The tag must match the version in Cargo.toml, so a release never ships a different build.
$cargoVersion = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
if ($Version -ne "v$cargoVersion") { throw "Version $Version does not match Cargo.toml ($cargoVersion)" }

if (-not $SkipTests) {
  Write-Host '== cargo test' -ForegroundColor Cyan
  cargo test --workspace
  if ($LASTEXITCODE -ne 0) { throw 'tests failed' }
}

Write-Host '== cargo build --release' -ForegroundColor Cyan
cargo build --release --workspace
if ($LASTEXITCODE -ne 0) { throw 'build failed' }

$dist = Join-Path $root 'dist\3zClick'
if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
New-Item -ItemType Directory -Force $dist, "$dist\config" | Out-Null

Copy-Item target\release\3zClick.exe, target\release\3zClick-KeyFlip.exe $dist
Copy-Item config\apps.json, config\bloat.json "$dist\config"
Copy-Item README.md, README.ar.md, LICENSE $dist

# What each folder is for, in both languages.
$readmes = [ordered]@{
  'fonts'      = @('ضع هنا ملفات الخطوط (.ttf أو .otf أو .ttc) لتثبيتها على كل جهاز.',
                   'Put font files (.ttf, .otf or .ttc) here to install them on each PC.')
  'wallpaper'  = @('ضع هنا صورة الخلفية (jpg أو png أو bmp). تُستخدم أول صورة بالترتيب الأبجدي.',
                   'Put the wallpaper image here (jpg, png or bmp). The first image in alphabetical order is used.')
  'wifi'       = @('هنا تُحفظ شبكات Wi-Fi عند الضغط على "تصدير" في البرنامج. تنبيه: كلمات المرور محفوظة بنص واضح.',
                   'Wi-Fi networks are saved here when you click "Export" in the program. Note: passwords are stored as plain text.')
  'installers' = @('ضع هنا ملفات تثبيت البرامج غير الموجودة في winget، وأضفها إلى config\apps.json.',
                   'Put installers for apps that are not in winget here, and add them to config\apps.json.')
  'webview2'   = @('اختياري: ضع هنا MicrosoftEdgeWebview2Setup.exe من موقع Microsoft للأجهزة التي لا تحتوي WebView2.',
                   'Optional: put MicrosoftEdgeWebview2Setup.exe from Microsoft here for PCs without WebView2.')
}
foreach ($k in $readmes.Keys) {
  $d = Join-Path $dist "assets\$k"
  New-Item -ItemType Directory -Force $d | Out-Null
  $text = $readmes[$k][0] + "`r`n`r`n" + $readmes[$k][1] + "`r`n"
  [IO.File]::WriteAllText((Join-Path $d 'README.txt'), $text, [Text.UTF8Encoding]::new($true))
}

# Local builds only: installers and the WebView2 runtime kept outside git.
foreach ($k in 'installers', 'webview2') {
  if (Test-Path $k) { Copy-Item "$k\*" (Join-Path $dist "assets\$k") -Force }
}

$zip = Join-Path $root "dist\3zClick-$Version-x64.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path $dist -DestinationPath $zip
$size = (Get-Item $zip).Length / 1MB
Write-Host ("== done: {0}  ({1:N1} MB)" -f $zip, $size) -ForegroundColor Green
