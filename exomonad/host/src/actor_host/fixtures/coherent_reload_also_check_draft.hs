import qualified Tidepool.Effects.Authored as Files
Right brokenModule <- Files.readFile "reload-inputs/also-check-broken.txt"
Right () <- Files.writeFile ".exomonad/Project/BrokenProbe.hs" brokenModule
display (reloadSentinel == 73)
