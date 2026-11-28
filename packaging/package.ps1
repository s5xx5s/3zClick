# Builds 3zClick and assembles dist\3zClick\ ready to copy to a USB stick.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

Write-Host '== cargo test' -ForegroundColor Cyan
cargo test --workspace
if ($LASTEXITCODE -ne 0) { throw 'tests failed' }

Write-Host '== cargo build --release' -ForegroundColor Cyan
cargo build --release --workspace
if ($LASTEXITCODE -ne 0) { throw 'build failed' }

$dist = Join-Path $PSScriptRoot 'dist\3zClick'
if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
New-Item -ItemType Directory -Force $dist, "$dist\config" | Out-Null

Copy-Item target\release\3zClick.exe $dist
Copy-Item target\release\3zClick-KeyFlip.exe $dist
Copy-Item config\apps.json, config\bloat.json "$dist\config"
Copy-Item README.txt $dist

$readmes = @{
  'fonts'      = 'ضع هنا ملفات الخطوط (.ttf أو .otf أو .ttc) لتثبيتها على كل جهاز.'
  'wallpaper'  = 'ضع هنا صورة الخلفية (jpg أو png أو bmp). تُستخدم أول صورة بالترتيب الأبجدي.'
  'wifi'       = 'هنا تُحفظ شبكات Wi-Fi عند الضغط على "تصدير" في البرنامج. تنبيه: كلمات المرور محفوظة بنص واضح.'
  'installers' = 'ضع هنا ملفات تثبيت البرامج غير الموجودة في winget، مثل rustdesk.msi (من موقع RustDesk الرسمي).'
  'webview2'   = 'اختياري: ضع هنا MicrosoftEdgeWebview2Setup.exe من موقع Microsoft للأجهزة التي لا تحتوي WebView2.'
}
foreach ($k in $readmes.Keys) {
  $d = Join-Path $dist "assets\$k"
  New-Item -ItemType Directory -Force $d | Out-Null
  [IO.File]::WriteAllText((Join-Path $d 'اقرأني.txt'), $readmes[$k], [Text.UTF8Encoding]::new($true))
}

# Installers for apps that are not in winget (e.g. rustdesk.msi), kept outside git.
if (Test-Path installers) {
  Copy-Item installers\* (Join-Path $dist 'assets\installers') -Force
}
# Offline WebView2 runtime installer for machines without it (saved as MicrosoftEdgeWebview2Setup.exe).
if (Test-Path webview2) {
  Copy-Item webview2\* (Join-Path $dist 'assets\webview2') -Force
}

$size = (Get-ChildItem $dist -Recurse -File | Measure-Object Length -Sum).Sum / 1MB
Write-Host ("== done: {0}  ({1:N1} MB)" -f $dist, $size) -ForegroundColor Green
