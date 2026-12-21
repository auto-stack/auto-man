{ lib, stdenv, autoInstallUiHostBin, installUiAppDir, desktopEntryFile }:
stdenv.mkDerivation {
  pname = "autonix-install-ui";
  version = "0.1.0";
  dontUnpack = true;

  installPhase = ''
    runHook preInstall
    mkdir -p "$out/bin" "$out/share/autonix/apps/install-ui" "$out/share/applications"
    cp "${autoInstallUiHostBin}" "$out/bin/auto-install-ui-host"
    chmod 0755 "$out/bin/auto-install-ui-host"
    cp -r "${installUiAppDir}/." "$out/share/autonix/apps/install-ui/"
    cp "${desktopEntryFile}" "$out/share/applications/autonix-install.desktop"
    runHook postInstall
  '';

  meta = {
    description = "AutoOS Software Search & Lightweight Manager (auto.install/1, user-scope)";
    mainProgram = "auto-install-ui-host";
    platforms = lib.platforms.linux;
  };
}
