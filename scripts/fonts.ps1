# 下载界面用的开源字体 Maple Mono CN（中英 2:1 等宽圆体，带中文）到 crates/app/assets/fonts（不进 git，约 37 MB）。
# 开发运行和打安装包前各跑一次；文件已在且哈希对得上就跳过。字体许可证是 SIL OFL 1.1。
# 只随约 140 MB 的压缩包发布：缺哪个字重才下载一次压缩包，从里面取出常规和粗体两个文件，界面的粗体是真字重
$dir = "$PSScriptRoot\..\crates\app\assets\fonts"
New-Item -ItemType Directory -Force $dir | Out-Null
$zipUrl = 'https://github.com/subframe7536/maple-font/releases/download/v7.9/MapleMono-CN.zip'
$fonts = @(
    @{ Name = 'MapleMono-CN-Regular.ttf'; Sha256 = 'e6338c3dca9a3bed3fb81f43c8bb8feca3b6ad54829f5a3229527d030a321dbd' },
    @{ Name = 'MapleMono-CN-Bold.ttf'; Sha256 = '99254c34b3fe3214fd4b5d39ceb7bdf9f2be5d4f99efc75bf3a9705f8f8b318e' }
)
$missing = @($fonts | Where-Object {
    $path = Join-Path $dir $_.Name
    -not ((Test-Path $path) -and (Get-FileHash $path -Algorithm SHA256).Hash -eq $_.Sha256)
})
if ($missing.Count -eq 0) { return }
$zip = Join-Path $dir 'MapleMono-CN.zip'
Invoke-WebRequest $zipUrl -OutFile $zip -UseBasicParsing
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::OpenRead($zip)
foreach ($f in $missing) {
    $path = Join-Path $dir $f.Name
    [IO.Compression.ZipFileExtensions]::ExtractToFile($archive.GetEntry($f.Name), $path, $true)
}
$archive.Dispose()
Remove-Item $zip
foreach ($f in $missing) {
    $hash = (Get-FileHash (Join-Path $dir $f.Name) -Algorithm SHA256).Hash
    if ($hash -ne $f.Sha256) { throw "$($f.Name) SHA-256 mismatch: $hash" }
}
