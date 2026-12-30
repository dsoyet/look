$ErrorActionPreference = 'Stop'
$source = Join-Path $env:APPDATA 'metavr/tools/meta-xr-operator/meta-xr-operator-standalone-public-v207.0.1/android'
$assets = 'dist/operator/assets/openxr/1/api_layers/implicit.d'
New-Item -Force -ItemType Directory $assets | Out-Null
Copy-Item "$source/libXrApiLayer_METAX_operator.so" dist/operator/lib/arm64-v8a/
Copy-Item "$source/XrApiLayer_METAX_operator.json" $assets

[xml]$xml = Get-Content -Raw android/AndroidManifest.xml
$android = $xml.manifest.GetNamespaceOfPrefix('android')
$xml.manifest.package = 'com.dsoyet.look.test'
$xml.manifest.application.label = 'Look Test'
foreach ($tag in 'uses-permission','uses-feature') {
    $node = $xml.CreateElement($tag)
    if ($tag -eq 'uses-feature') {
        $null = $node.SetAttribute('name', $android, 'com.oculus.experimental.enabled')
        $null = $node.SetAttribute('required', $android, 'false')
    } else {
        $null = $node.SetAttribute('name', $android, 'android.permission.INTERNET')
    }
    $null = $xml.manifest.InsertBefore($node, $xml.manifest.application)
}
$xml.Save("$PWD/dist/operator/AndroidManifest.xml")
