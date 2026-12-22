{
  description = "Ferrite, a Minecraft: Java Edition launcher";

  # The channel's own archive rather than github:NixOS/nixpkgs, which would
  # ask GitHub's rate-limited API. flake.lock pins the exact release.
  inputs.nixpkgs.url = "https://channels.nixos.org/nixos-26.11/nixexprs.tar.xz";

  outputs =
    { self, nixpkgs }:
    let
      # Nixpkgs 26.11 no longer supports Macs with an Intel processor.
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      eachSystem =
        f:
        nixpkgs.lib.genAttrs systems (
          system: f (nixpkgs.legacyPackages.${system}.callPackage ./packaging/nix { })
        );
    in
    {
      packages = eachSystem (ferrite: {
        default = ferrite.ferrite;
        inherit (ferrite) cli ui portable;
      });

      checks = eachSystem (ferrite: {
        inherit (ferrite) core-tests ui-tests;
      });

      devShells = eachSystem (ferrite: {
        default = ferrite.shell;
      });

      formatter = nixpkgs.lib.genAttrs systems (system: nixpkgs.legacyPackages.${system}.nixfmt);
    };
}
