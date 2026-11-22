{-# LANGUAGE BangPatterns #-}
-- | Strict bounded prefixes without reserving the entire byte ceiling.
-- Callers read their limit plus one byte to detect oversized or growing files.
module Tidepool.BoundedRead
  ( readFileAtMost, hGetAtMost, fileObservationTotals
  , FileObservations, FileObservation(..), withFileObservations, observeFile ) where

import Control.Exception (evaluate)
import Control.Monad (when)
import Crypto.Hash.SHA256 qualified as SHA
import Data.ByteString qualified as BS
import Data.ByteString.Lazy qualified as BL
import Data.IORef (IORef, newIORef, readIORef, modifyIORef')
import Data.Map.Strict qualified as Map
import Numeric (showHex)
import System.IO (Handle, IOMode(ReadMode), withBinaryFile)
import Tidepool.Timing (readTimingEnabled, emitCount)

-- One read-only proof observes each literal path once. Only its digest and
-- length survive the read; this owner must not span compiler effects or proofs.
newtype FileObservations = FileObservations (IORef (Map.Map FilePath FileObservation))

data FileObservation = FileObservation
  { observedSha256 :: String, observedByteCount :: Int } deriving (Eq, Show)

withFileObservations :: (FileObservations -> IO a) -> IO a
withFileObservations action = newIORef Map.empty >>= action . FileObservations

fileObservationTotals :: FileObservations -> IO (Int,Integer)
fileObservationTotals (FileObservations reference) = do
  observations <- readIORef reference
  pure (Map.size observations, sum (map (toInteger . observedByteCount) (Map.elems observations)))

observeFile :: FileObservations -> FilePath -> Maybe Int -> IO FileObservation
observeFile (FileObservations reference) path bound = do
  previous <- Map.lookup path <$> readIORef reference
  observation <- case previous of
    Just value -> pure value
    Nothing -> do
      (digest,count) <- withBinaryFile path ReadMode $ \handle ->
        hashContents handle SHA.init 0
      let sha = concatMap byteHex (BS.unpack digest)
          value = FileObservation sha count
      _ <- evaluate (length sha)
      modifyIORef' reference (Map.insert path value)
      timing <- readTimingEnabled
      emitCount timing ("hash_bytes.observed_file." ++ sha) (fromIntegral count)
      pure value
  when (maybe False (observedByteCount observation >) bound)
    (fail "exact scope artifact exceeds its byte bound")
  pure observation
  where
    -- Read one extra byte at a finite limit, including when the limit is zero.
    -- Publication needs the digest and length, so consume each chunk once.
    hashContents handle !context !count = do
      let room = maybe maxBound id bound - count
          chunkSize = 32 * 1024
          requestSize = if room >= chunkSize then chunkSize else max 1 (room + 1)
      chunk <- BS.hGetSome handle requestSize
      let size = BS.length chunk
      when (size > room) (fail "exact scope artifact exceeds its byte bound")
      if BS.null chunk
        then pure (SHA.finalize context,count)
        else hashContents handle (SHA.update context chunk) (count + size)
    byteHex byte = let digits = showHex byte ""
                   in replicate (2 - length digits) '0' ++ digits

readFileAtMost :: FilePath -> Int -> IO BS.ByteString
readFileAtMost path count = withBinaryFile path ReadMode $ \handle ->
  hGetAtMost handle count

-- Force every chunk and the strict result before the caller closes its handle.
-- Allocation follows bytes actually read, with bounded chunk overhead.
hGetAtMost :: Handle -> Int -> IO BS.ByteString
hGetAtMost handle count = do
  chunks <- BL.hGet handle (fromIntegral count)
  let bytes = BL.toStrict chunks
  _ <- evaluate (BS.length bytes)
  pure bytes
