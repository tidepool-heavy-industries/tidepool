{-# LANGUAGE OverloadedStrings #-}

-- The manifest identifies an ordered inventory. Only missing interfaces and
-- projected groups cross the World boundary, each at most once.
module Tidepool.WorldRowInventory
  (validateWorldRowSizes, encodeValidatedArchive, writeWorldRowInventory) where

import Codec.CBOR.Write (toLazyByteString)
import Control.Monad (foldM, forM_, when)
import qualified Data.ByteString as BS
import qualified Data.Set as Set
import qualified Data.Text as T
import qualified Data.Text.Encoding as TE
import Data.Word (Word64)
import System.FilePath ((</>))
import Tidepool.ArtifactBytes (ArtifactBytes, artifactBytes, captureArtifactBytes)
import Tidepool.ExactScope (FreshOutputSeals, writeFreshOutputStream)
import Tidepool.ExecutionEncode
  ( ModuleProductEncoding, moduleProductInput, moduleProductSize, moduleFragments, moduleProductArchive
  , logicalFragmentSizes, fragmentEnvelopeSizes, fragmentManifest, fragmentPack, fragmentBodyCount )
import Tidepool.ExecutionSchema (projectedOriginalOrdinal)
import Tidepool.Timing (emitCount)

-- Check the receiving InventoryDecodeLimits before the native seal forces any
-- singleton digest. Group bytes and the interface are already compiler-owned.
worldInventoryLimit :: Integer
worldInventoryLimit = 4 * 1024 * 1024 * 1024

checkWorldRowLimit :: String -> Integer -> Integer -> IO ()
checkWorldRowLimit field amount limit = when (amount > limit) $
  fail ("World module " ++ field ++ " " ++ show amount ++ " exceeds " ++ show limit)

validateWorldRowSizes :: [ModuleProductEncoding] -> IO ()
validateWorldRowSizes = go 0 0 0 0
  where
    go _ _ _ _ [] = pure ()
    go count bodies used entriesAndBodies (row:rest) = do
      let (unit,name,interface,_) = moduleProductInput row
          len = moduleProductSize row
          next = used + len
      when (T.null unit || T.null name || BS.null interface) (fail "World module row has empty owner or interface")
      forM_ [unit,name] $ \field ->
        checkWorldRowLimit "owner name bytes" (toInteger (BS.length (TE.encodeUtf8 field))) (1024 * 1024)
      checkWorldRowLimit "singleton bytes" len (64 * 1024 * 1024)
      checkWorldRowLimit "expanded singleton bytes" next worldInventoryLimit
      let (bodyCount,bodySize) = logicalFragmentSizes row
          n = count + 1
          slots = bodies + bodyCount
          content = entriesAndBodies + bodySize
          full = fragmentEnvelopeSizes n slots + content
      checkWorldRowLimit "manifest and complete pack bytes" full worldInventoryLimit
      go n slots next content rest

validateInventory :: [ModuleProductEncoding] -> IO ()
validateInventory encodings = do
  validateWorldRowSizes encodings
  _ <- foldM uniqueOwner Set.empty encodings
  pure ()
  where
    uniqueOwner owners row = do
      let (unit,name,_,groups) = moduleProductInput row
          owner = (unit,name)
      when (Set.member owner owners) (fail "World module manifest repeats an owner")
      when (length groups /= Set.size (Set.fromList (map projectedOriginalOrdinal groups)))
        (fail "World module manifest repeats a group ordinal")
      pure (Set.insert owner owners)

encodeValidatedArchive :: [ModuleProductEncoding] -> IO ArtifactBytes
encodeValidatedArchive encodings = do
  validateInventory encodings
  let (size,archive) = moduleProductArchive encodings
  checkWorldRowLimit "archive bytes" size worldInventoryLimit
  pure (captureArtifactBytes archive)

writeWorldRowInventory :: Bool -> FilePath -> Set.Set (BS.ByteString,Word64) -> [ModuleProductEncoding]
  -> IO (FilePath,ArtifactBytes,Integer,(FreshOutputSeals,(FilePath,BS.ByteString)))
writeWorldRowInventory timing directory offered encodings = do
  -- A caller can stage a previously admitted ordinary product. Confirm the
  -- same limits before that route can request a manifest or a pack.
  validateInventory encodings
  let plan = moduleFragments offered encodings
      manifestPath = directory </> "module-product-manifest.cbor"
      packPath = directory </> "module-product-pack.cbor"
      manifest = captureArtifactBytes (fragmentManifest plan)
      (packSize,pack) = fragmentPack plan
      manifestSize = toInteger (BS.length (artifactBytes manifest))
  BS.writeFile manifestPath (artifactBytes manifest)
  (packSeal,packDigest) <- writeFreshOutputStream packPath packSize (toLazyByteString pack)
  emitCount timing "original_manifest_written_bytes" (fromInteger manifestSize)
  emitCount timing "original_pack_written_bytes" (fromInteger packSize)
  emitCount timing "original_pack_fragments" (fromIntegral (fragmentBodyCount plan))
  pure (manifestPath,manifest,manifestSize + packSize,(packSeal,(packPath,packDigest)))
