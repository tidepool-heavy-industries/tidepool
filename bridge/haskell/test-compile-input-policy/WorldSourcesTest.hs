module WorldSourcesTest (worldSourcesTests) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless, when)
import qualified Data.ByteString as BS
import Data.Either (isLeft, isRight)
import Data.Maybe (isJust)
import qualified Data.Map.Strict as Map
import GHC.Utils.Fingerprint (fingerprintByteString)
import System.Directory (getTemporaryDirectory, makeAbsolute, removeFile)
import System.IO (hClose, openBinaryTempFile)
import Tidepool.ArtifactBytes (artifactDigestBytes, captureArtifactBytes)
import Tidepool.DependencyEvidence
  ( DependencyCandidate(LiteralCandidate), DependencyQualifier(..), DependencyResolution(..), DependencySource(..) )
import Tidepool.ExactScope (decodeWorldSources)
import Tidepool.Test.Runner (TestTree, testCase, testGroup)
import Tidepool.WorldSources

worldSourcesTests :: TestTree
worldSourcesTests = testGroup "immutable World sources"
  [ testCase "conflicting files and overlapping roots refuse at admission" admission
  , testCase "ordered lookup binds boot to the ordinary winner" search
  , testCase "implicit resolutions distinguish obstruction and absence" verify
  , testCase "generated sources bind the issued file or resident bytes" generated
  ]

domain :: BS.ByteString
domain = BS.replicate 32 1

admission :: IO ()
admission = do
  let frame body = count (BS.length body) <> body
      count n = BS.pack [fromIntegral (n `div` (256 ^ k)) | k <- [0..3 :: Int]]
      capture paths = decodeWorldSources ("TPCSRC01" <> frame "origin" <> count 1 <> count (length paths)
        <> foldMap (\path -> frame path <> frame "body") paths)
  unless (isRight (capture ["A.hs","A/B.hs"])
      && isLeft (capture ["A","A/B.hs"]) && isLeft (capture ["A","A.hs","A/B.hs"]))
    (fail "wire admission failed to distinguish a shared stem from a parent file")
  forM_ [["/a","/a"],["/a","/a/b"],["/a/../b"],["relative"]] $ \labels ->
    unless (isLeft (worldSources domain [(root,Map.empty) | root <- labels]))
      (fail ("ambiguous source roots " ++ show labels))
  forM_ [".","../escape","/escape","A//B.hs","A/","A/./B.hs","A\0.hs"] $ \path ->
    unless (isLeft (capture [path])) (fail ("admitted malformed capture " ++ show path))

fixture :: IO WorldSources
fixture = either fail pure (worldSources domain
  [ ("/z",Map.fromList [("A/B.lhs","first"),("A/B.hsig","signature"),("A/B.hs-boot","orphan")
      ,("C.hs","c"),("C.lhs","other"),("C.hs-boot","boot"),("D.hs/Child","directory")
      ,("E","parent"),("F.lhsig","signature"),("G.hs-boot","orphan")])
  , ("/z2",Map.fromList [("A/B.hs","second"),("A/B.hs-boot","second-boot"),("D.hs","later")
      ,("E/F.hs","later"),("G.hs","g"),("G.hs-boot","g-boot"),("Η/Μ.hs","unicode")]) ])

search :: IO ()
search = do
  sources <- fixture
  let expect name boot label bytes = case lookupModule sources name boot of
        Present file | sourceLabel file == label && sourceBytes file == bytes
          && sourceDigest file == artifactDigestBytes (captureArtifactBytes bytes)
          && sourceFingerprint file == fingerprintByteString bytes -> pure ()
        _ -> fail ("wrong ordered source " ++ label)
  expect "A.B" False "/z/A/B.lhs" "first"
  expect "C" False "/z/C.hs" "c"
  expect "C" True "/z/C.hs-boot" "boot"
  expect "F" False "/z/F.lhsig" "signature"
  expect "G" True "/z2/G.hs-boot" "g-boot"
  expect "Η.Μ" False "/z2/Η/Μ.hs" "unicode"
  case lookupModule sources "A.B" True of
    Absent -> pure ()
    _ -> fail "missing matching boot selected another source's companion"
  case lookupPath sources "/z2/A/B.hs" of
    Present file | sourceOrdinal file == 1 && sourceRelative file == "A/B.hs" -> pure ()
    _ -> fail "exact label lookup followed module precedence"
  forM_ ["/z3/A/B.hs","/z/../z2/A/B.hs","/z//C.hs","relative"] $ \path ->
    case (lookupPath sources path,lookupSource sources path) of
      (Outside,Nothing) -> pure ()
      _ -> fail ("escaped namespace " ++ show path)

verify :: IO ()
verify = do
  sources <- fixture
  let check row = verifyResolutions sources [row]
      home name path = DependencyResolution DependencyUnqualified name False path []
      selected = home "A.B" (Just "/z/A/B.lhs")
      prefix = map LiteralCandidate ["/z/A/B.hs","/z/A/B.lhs"]
      package = (home "C" Nothing) {dependencyResolutionQualifier = DependencyOtherUnit "other"}
  unless (all (isRight . check)
      [selected,selected {dependencyResolutionQualifier=DependencyThisUnit "main"},home "Absent" Nothing,package]
      && all (isLeft . check) [home "A.B" Nothing,home "A.B" (Just "/z2/A/B.hs")
        , selected {dependencyResolutionPaths=prefix}
        , package {dependencyResolutionSelected=Just "/z/C.hs"}])
    (fail "changed resolution, package qualification or prefix was accepted")
  forM_ [("D","/z2/D.hs"),("E.F","/z2/E/F.hs")] $ \(name,later) ->
    case lookupModule sources name False of
      Unavailable | all (\winner -> check (home name winner) == Left (UnavailableCandidate name))
                      [Nothing,Just later] -> pure ()
      _ -> fail ("blocked candidate authorized a later winner or absence " ++ name)

generated :: IO ()
generated = do
  sources <- fixture
  Just file <- pure (lookupSource sources "/z/C.hs")
  let captured = sourceEvidence file
      hash = sourceSha256 file
  directory <- getTemporaryDirectory >>= makeAbsolute
  let temporary = do
        (path,handle) <- openBinaryTempFile directory "world-generated"
        hClose handle
        pure path
  bracket temporary removeFile $ \path -> do
    BS.writeFile path (sourceBytes file)
    let target = DependencySource path hash
        rows = [captured,target]
        refuse claim inputs = do
          verified <- verifyStageSources sources FileStage claim inputs
          when (isJust verified) (fail "invalid World stage sources were accepted")
    Just checked <- verifyStageSources sources FileStage target rows
    unchanged <- recheckGeneratedSource checked
    unless unchanged (fail "unchanged generated source was refused")
    refuse target [captured]
    refuse target (target:rows)
    refuse captured [captured]
    let absent = DependencySource "/z/Missing.hs" hash
    refuse absent [absent]
    refuse target [captured {dependencySourceSha256="wrong"},target]
    refuse target [target {dependencySourceSha256="wrong"}]
    refuse target [target,DependencySource (path ++ ".unknown") hash]
    BS.writeFile path "changed"
    accepted <- recheckGeneratedSource checked
    when accepted (fail "changed target survived World publication")
    refuse target rows
    let resident = ResidentStage (captureArtifactBytes (sourceBytes file))
    Just immutable <- verifyStageSources sources resident target rows
    retained <- recheckGeneratedSource immutable
    unless retained (fail "an unrelated file changed a resident source")
    wrong <- verifyStageSources sources (ResidentStage (captureArtifactBytes "changed")) target rows
    when (isJust wrong) (fail "resident source accepted a different body")
    duplicate <- verifyStageSources sources resident target (target:rows)
    when (isJust duplicate) (fail "resident source accepted a second owner")
